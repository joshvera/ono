import assert from "node:assert/strict";
import { test } from "node:test";
import { agents, project, projects, sessionStatus } from "#otp/queries";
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
  const { projectId, orchestrator, worker } = account;
  account.open(null);
  const last = account.open(projectId);
  const first = list(account, { projectId, status: ["starting"], limit: 2 });
  assert.deepEqual(ids(first), [orchestrator, worker]);
  assert.equal(first.cursor, worker);
  account.tell(worker, { type: "working" });
  const rest = list(account, { projectId, status: ["starting"], limit: 2, cursor: first.cursor });
  assert.deepEqual([ids(rest), rest.cursor], [[last], null]);
  assert.equal(agents(account.state, { cursor: "gone" }).error.code, "invalid_argument");
});

test("project snapshots derive members and invalidate stale writes across the account", () => {
  const account = Account.team();
  const { projectId, orchestrator, worker } = account;
  const other = account.project("Other");
  const read = () => project(account.state, { projectId }).value;
  const check = (change, expected) => {
    const before = read();
    change();
    const snapshot = read();
    assert.equal(snapshot.revision, before.revision + 1);
    assert.deepEqual(snapshot.members.map(s => s.id), expected());
    assert.equal("members" in snapshot.project || "revision" in snapshot.project, false);
    const list = projects(account.state, {});
    assert.equal(list.revision, snapshot.revision);
    assert.deepEqual(list.projects[0], { project: snapshot.project, members: snapshot.members });
    assert.equal(account.run("projects_update", { projectId: other, revision: before.revision, pinned: true }), false);
    assert.equal(account.refused, "revision_conflict");
  };
  let added;
  check(() => { added = account.open(projectId); }, () => [orchestrator, worker, added]);
  account.end(added);
  let wake;
  check(() => {
    account.run("agents_wake", { agentId: added });
    [wake] = account.sent("host_command");
  }, () => [orchestrator, worker, added, wake.session]);
  check(() => account.must({ type: "host_result", request: wake.request, session: wake.session,
    result: { type: "failed", reason: "no tab" } }), () => [orchestrator, worker, added]);
  check(() => account.run("agents_delete", { agentId: added, mode: "erase" }), () => [orchestrator, worker]);
  check(() => account.run("projects_move", { sessions: [worker], projectId: other, revision: read().revision }),
    () => [orchestrator]);
});
