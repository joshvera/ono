import assert from "node:assert/strict";
import { test } from "node:test";
import { agents, sessionStatus } from "#otp/queries";
import { Account, completed } from "./helpers.mjs";

const list = (account, by = {}) => agents(account.state, by).value;
const ids = page => page.items.map(({ id }) => id);

test("status follows the events of a session, and each filter finds it under that status only", () => {
  const account = new Account();
  account.online();
  const session = account.open(null);
  const all = ["starting", "idle", "working", "input_required", "unavailable", "archived"];
  const is = expected => {
    assert.equal(sessionStatus(account.state.sessions.get(session)), expected);
    assert.deepEqual(all.filter(status => ids(list(account, { status: [status] })).length), [expected]);
  };
  is("starting");
  // A question at startup comes before the first idle.
  account.tell(session, { type: "blocked", on: "trust", record: null });
  is("input_required");
  account.tell(session, { type: "unblocked", record: null });
  account.ready(session);
  is("idle");
  const turn = account.tell(session, { type: "working" });
  is("working");
  account.tell(session, { type: "blocked", on: "hooks", record: "hooks" });
  is("input_required");
  // The turn is over, but another record still waits for a person.
  account.tell(session, completed(turn));
  is("input_required");
  account.tell(session, { type: "unblocked", record: "hooks" });
  is("idle");
  account.end(session);
  is("unavailable");
  account.run("agents_delete", { agentId: session, mode: "archive" });
  is("archived");
  assert.deepEqual(ids(list(account)), []);
});

test("an open gate wins over a turn that may be stale", () => {
  const account = Account.team();
  account.tell(account.worker, { type: "working" });
  account.ready(account.worker);
  assert.equal(sessionStatus(account.state.sessions.get(account.worker)), "idle");
});

test("pages are full after filtering, and a cursor survives its session changing status", () => {
  const account = Account.team();
  const { projectId, coordinator, worker } = account;
  account.open(null);
  const last = account.open(projectId);
  const first = list(account, { projectId, status: ["starting"], limit: 2 });
  assert.deepEqual(ids(first), [coordinator, worker]);
  assert.equal(first.cursor, worker);
  account.tell(worker, { type: "working" });
  const rest = list(account, { projectId, status: ["starting"], limit: 2, cursor: first.cursor });
  assert.deepEqual([ids(rest), rest.cursor], [[last], null]);
  assert.equal(agents(account.state, { cursor: "gone" }).error.code, "invalid_argument");
});
