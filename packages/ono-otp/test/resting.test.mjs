import assert from "node:assert/strict";
import { test } from "node:test";
import { cancelled, sessionStatus } from "#otp/queries";
import { Account, completed } from "./helpers.mjs";

const status = account => sessionStatus(account.state.sessions.get(account.worker));

/** The worker's turn is over, and shells that it started still run. */
function resting({ prompted = false } = {}) {
  const account = Account.team();
  account.ready(account.orchestrator);
  const turn = account.tell(account.worker, { type: "working" });
  if (prompted) assert.ok(account.prompt(account.worker, "next"));
  account.ready(account.worker);
  return Object.assign(account, { turn });
}

test("a prompt that waits is sent although the turn is still open", () => {
  const account = resting({ prompted: true });
  assert.equal(account.delivery().text, "next");
});

test("a worker at rest beside its shells is idle, and never silent", () => {
  const account = resting();
  assert.equal(status(account), "idle");
  account.pass(10 * 60);
  assert.deepEqual(account.given, []);
  account.tell(account.worker, { type: "resting", turn: account.turn });
  assert.equal(status(account), "idle");
  assert.deepEqual(account.given, [
    `[Supervision: completed] h:${account.worker}\nturn ${account.turn} stopped (background jobs still running)`,
  ]);
});

test("one that goes on by itself works again, tells nobody, and can be silent", () => {
  const account = resting();
  account.tell(account.worker, { type: "continued", turn: account.turn });
  assert.equal(status(account), "working");
  assert.ok(account.prompt(account.worker, "later"));
  assert.deepEqual(account.sent("deliver"), []);
  assert.ok(account.run("agents_cancel", { agentId: account.worker, submissionId: "later" }));
  account.pass(29);
  assert.deepEqual(account.given, []);
  account.pass(1);
  assert.match(account.given.join(), /^\[Supervision: silent\] /);
});

test("a prompt that was given up on is not repeated unasked if the agent has gone on since", () => {
  const account = resting();
  const before = account.state.sessions.get(account.worker).lastTurn;
  account.tell(account.worker, { type: "continued", turn: account.turn });
  assert.equal(account.state.sessions.get(account.worker).lastTurn, before + 2);
});

test("at rest there is nothing to stop", () => {
  for (const ask of [
    account => account.run("agents_cancel", { agentId: account.worker }),
    account => account.prompt(account.worker, "now", "interrupt"),
  ]) {
    const account = resting();
    assert.ok(ask(account));
    assert.deepEqual(account.sent("stop"), []);
    assert.deepEqual(account.state.stops, []);

    const working = resting();
    working.tell(working.worker, { type: "continued", turn: working.turn });
    assert.ok(ask(working));
    assert.deepEqual(working.sent("stop").map(({ stop }) => stop.turn), [working.turn]);
  }
});

test("a cancel at rest is answered at once, and says that nothing was pressed", () => {
  const account = resting({ prompted: true });
  const { key } = account.delivery();
  account.tell(account.worker, completed(account.turn));
  const turn = account.tell(account.worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.answer(key, { type: "delivered" });
  account.ready(account.worker);
  const value = { status: "stop", stop: { session: account.worker, turn }, result: "unavailable" };
  for (const submissionId of [undefined, "next"]) {
    assert.ok(account.run("agents_cancel", { agentId: account.worker, ...(submissionId && { submissionId }) }));
    assert.deepEqual(account.sent("stop"), []);
    assert.deepEqual(cancelled(account.state, account.worker, submissionId), { ok: true, value });
  }
  account.tell(account.worker, { type: "continued", turn });
  assert.ok(account.run("agents_cancel", { agentId: account.worker }));
  assert.equal(cancelled(account.state, account.worker), null);
});

test("a question from before the rest is no answer to a cancel at rest", () => {
  const account = Account.team();
  const { worker } = account;
  const turn = account.tell(worker, { type: "working" });
  const answer = () => cancelled(account.state, worker).value.result;
  account.tell(worker, { type: "blocked", on: "permission", record: null });
  assert.ok(account.run("agents_cancel", { agentId: worker }));
  account.must({ type: "stop_result", stop: { session: worker, turn }, result: "blocked" });
  assert.equal(answer(), "blocked");
  account.tell(worker, { type: "unblocked", record: null });
  account.ready(worker);
  assert.ok(account.run("agents_cancel", { agentId: worker }));
  assert.deepEqual(account.sent("stop"), []);
  assert.equal(answer(), "unavailable");
});

test("what was last heard of a worker at rest is no answer while its host is offline", () => {
  const account = resting();
  account.offline();
  assert.equal(account.run("agents_cancel", { agentId: account.worker }), false);
  assert.equal(account.refused, "host_offline");
});

test("an interrupt that finds the agent at work again stops that turn, whichever is heard first", () => {
  for (const isToldFirst of [true, false]) {
    const account = resting();
    const goesOn = () => account.tell(account.worker, { type: "continued", turn: account.turn });
    assert.ok(account.prompt(account.worker, "now", "interrupt"));
    const { key } = account.delivery();
    if (isToldFirst) goesOn();
    account.busy(key, "working");
    assert.deepEqual(account.sent("stop").map(({ stop }) => stop.turn), [account.turn]);
    if (!isToldFirst) goesOn();
    assert.equal(account.state.stops.length, 1);
  }
});

test("an interrupt that is asked about again after a reconnect stops the turn that it was sent in, and no other", () => {
  for (const isOver of [false, true]) {
    const account = resting();
    assert.ok(account.prompt(account.worker, "now", "interrupt"));
    const { key } = account.delivery();
    if (isOver) {
      account.tell(account.worker, completed(account.turn));
      account.tell(account.worker, { type: "working" });
    } else account.tell(account.worker, { type: "continued", turn: account.turn });
    account.offline();
    account.online();
    assert.ok(account.sent("deliver").some(({ delivery }) => delivery.attempt === key.attempt));
    account.busy(key, "working");
    assert.deepEqual(account.sent("stop").map(({ stop }) => stop.turn), isOver ? [] : [account.turn]);
  }
});

test("an interrupt that goes to the next orchestrator does not stop the turn of the last one", () => {
  const account = Account.team();
  const { orchestrator, worker, projectId } = account;
  const turn = account.tell(orchestrator, { type: "working" });
  account.ready(orchestrator);
  assert.ok(account.prompt(orchestrator, "now", "interrupt"));
  const { key } = account.delivery();
  account.promote(projectId, worker);
  account.tell(orchestrator, { type: "continued", turn });
  account.busy(key, "working");
  assert.deepEqual(account.state.stops, []);
  account.ready(worker);
  assert.equal(account.delivery().text, "now");
});

test("an interrupt that a person's own turn has forestalled does not stop that", () => {
  const account = Account.team();
  account.ready(account.worker);
  assert.ok(account.prompt(account.worker, "now", "interrupt"));
  const { key } = account.delivery();
  account.tell(account.worker, { type: "working" });
  account.busy(key, "working");
  assert.deepEqual(account.state.stops, []);
});

test("one at rest that a person's text keeps from being prompted is not silent", () => {
  const account = resting({ prompted: true });
  const { key } = account.delivery();
  account.must({ type: "composer_refusal", session: account.worker, refused: true });
  account.busy(key, "composer");
  account.tell(account.worker, { type: "resting", turn: account.turn });
  account.pass(4 * 60);
  assert.doesNotMatch(account.given.join(), /Supervision: silent/);
});

/** What else can shut the gate of one at rest. */
const shutting = {
  "is on its way": () => {},
  "is on its way, and then meets a person's text": () => {},
  "was given up on, and settled by a person": (account, key) => {
    account.must({ type: "unresolved", key });
    account.must({ type: "settle", settle: { ...key, action: "release" } });
    account.must({ type: "settled", key, gateOpen: false });
    account.must({ type: "tab_hold", state: "dirty", key: { session: key.session, attempt: key.attempt } });
  },
};

/** At rest for ten minutes, with a prompt that keeps the next one out, and the orchestrator on another host. */
function shutAtRest(how) {
  const account = resting({ prompted: true });
  const { key } = account.delivery();
  shutting[how](account, key);
  return Object.assign(account, { key });
}
const stuckBehind = account => [...account.state.stuck.values()].map(({ cause }) => cause);

for (const how of Object.keys(shutting)) {
  test(`one at rest is not silent once its rest is reported while a prompt ${how}`, () => {
    const account = shutAtRest(how);
    account.tell(account.worker, { type: "resting", turn: account.turn });
    if (how.endsWith("text")) {
      account.must({ type: "composer_refusal", session: account.worker, refused: true });
      account.busy(account.key, "composer");
    }
    assert.equal(account.state.sessions.get(account.worker).silence, null);
    if (how !== "is on its way") assert.deepEqual(stuckBehind(account), ["composer"]);
    account.pass(4 * 60);
    assert.doesNotMatch(account.given.join(), /Supervision: silent/);
  });

  test(`a delete that fails starts no silence of one at rest while a prompt ${how}`, () => {
    const account = shutAtRest(how);
    account.run("agents_delete", { agentId: account.worker, mode: "archive" });
    const [{ request }] = account.sent("host_command");
    account.must({ type: "host_result", request, session: account.worker, result: { type: "failed", reason: "no" } });
    assert.equal(account.state.sessions.get(account.worker).silence, null);
  });
}

test("a turn that begins while a delete is on its way is silent from the time that the delete has failed", () => {
  const account = resting();
  account.run("agents_delete", { agentId: account.worker, mode: "archive" });
  const [{ request }] = account.sent("host_command");
  account.tell(account.worker, { type: "continued", turn: account.turn });
  account.pass(60);
  account.must({ type: "host_result", request, session: account.worker, result: { type: "failed", reason: "no" } });
  account.pass(29);
  assert.doesNotMatch(account.given.join(), /Supervision: silent/);
  account.pass(1);
  assert.match(account.given.join(), /Supervision: silent/);
});

test("the turn that a prompt ends at rest completes for the orchestrator", () => {
  const account = resting({ prompted: true });
  const { key } = account.delivery();
  account.tell(account.worker, completed(account.turn));
  const turn = account.tell(account.worker, { type: "working" });
  account.must({ type: "turn_linked", key, turn });
  account.answer(key, { type: "delivered" });
  assert.equal(account.state.sessions.get(account.worker).activeTurn, turn);
  assert.match(account.given.at(-1), new RegExp(`turn ${account.turn} completed`));
});
