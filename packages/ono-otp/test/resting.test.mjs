import assert from "node:assert/strict";
import { test } from "node:test";
import { sessionStatus } from "#otp/queries";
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
