// `ono restart`: the step that wakes an orchestrator and gives it the role again (RFD 0010).
import assert from "node:assert/strict";
import { test } from "node:test";
import { project } from "ono-otp/queries";
import { restartable, restored } from "../src/restart.ts";
import { Account } from "./helpers.mjs";

const holder = a => a.state.projects.get(a.projectId).orchestrator;
const session = (a, id) => a.state.sessions.get(id);
const restart = (a, id = a.orchestrator) => a.send({ type: "restart", session: id });

test("only the holder of the role can be restarted, and asking changes nothing", () => {
  const a = Account.team();
  const before = a.state;
  assert.deepEqual(restartable(a.state, a.orchestrator), { successor: null, role: "same", error: null });
  assert.equal(restartable(a.state, a.worker).role, "other");
  assert.match(restartable(a.state, a.worker).error, /not the orchestrator/);
  assert.match(restartable(a.state, "nobody").error, /no such session/);
  assert.equal(a.state, before);
});

test("a restored orchestrator holds the role again, and does not supervise itself", () => {
  const a = Account.team();
  a.end(a.orchestrator);
  assert.equal(holder(a), "vacant");
  assert.equal(restart(a), true);
  const { successor, role, error } = restored(a.state, a.orchestrator);
  assert.deepEqual([role, error], ["new", null]);
  assert.equal(holder(a).session, successor);
  assert.equal(session(a, successor).resumedFrom, a.orchestrator);
  assert.equal(session(a, successor).assignment.role, "orchestrator");
  assert.deepEqual([...a.state.supervisions.values()].filter(({ worker }) => worker === successor), []);
  const opened = a.sent("host_command");
  assert.deepEqual(opened.map(({ command }) => command.name), ["agents_wake"]);
});

test("asking to restore again opens nothing more", () => {
  const a = Account.team();
  a.end(a.orchestrator);
  restart(a);
  const { successor } = restored(a.state, a.orchestrator);
  const sessions = a.state.sessions.size;
  assert.equal(restart(a), true);
  assert.equal(a.state.sessions.size, sessions);
  assert.deepEqual(a.sent("host_command"), []);
  assert.equal(restored(a.state, a.orchestrator).successor, successor);
});

test("a role that somebody else has by then is left to them, and the conversation is reopened as a worker", () => {
  const a = Account.team();
  a.end(a.orchestrator);
  a.promote(a.projectId, a.worker);
  assert.equal(restart(a), true);
  const { successor, role, error } = restored(a.state, a.orchestrator);
  assert.equal(role, "other");
  assert.match(error, /as a worker/);
  assert.equal(holder(a).session, a.worker);
  assert.equal(session(a, successor).assignment.role, "worker");
});

test("a conversation that somebody else has woken is given the vacant role", () => {
  const a = Account.team();
  a.end(a.orchestrator);
  a.run("agents_wake", { agentId: a.orchestrator });
  const { successor } = restored(a.state, a.orchestrator);
  assert.equal(holder(a), "vacant");
  assert.equal(restart(a), true);
  assert.equal(restored(a.state, a.orchestrator).role, "new");
  assert.equal(holder(a).session, successor);
});

test("a prompt that names the session and would be cancelled with it stops a restart", () => {
  const a = Account.team();
  a.prompt(a.worker, "for the worker");
  a.promote(a.projectId, a.worker);
  assert.match(restartable(a.state, a.worker).error, /this session alone/);
});

test("an open that fails leaves the role vacant, and says so", () => {
  const a = Account.team();
  a.end(a.orchestrator);
  restart(a);
  const [{ request, session: opened }] = a.sent("host_command");
  a.must({ type: "host_result", request, session: opened, result: { type: "failed", reason: "no" } });
  const { successor, role } = restored(a.state, a.orchestrator);
  assert.deepEqual([successor, role], [null, "vacant"]);
});

test("an open session or a worker is not restored", () => {
  const a = Account.team();
  assert.equal(restart(a), false);
  a.end(a.worker);
  assert.equal(restart(a, a.worker), false);
  assert.equal(holder(a).session, a.orchestrator);
});

test("what is prompted to the orchestrator during a restart goes to the session that resumes it", () => {
  const a = Account.team();
  a.ready(a.orchestrator);
  a.prompt(a.orchestrator, "go");
  a.busy(a.delivery().key, "closing");
  a.end(a.orchestrator);
  restart(a);
  a.ready(restored(a.state, a.orchestrator).successor);
  assert.deepEqual([a.delivery().text, a.delivery().key.session], ["go", restored(a.state, a.orchestrator).successor]);
});

test("a prompt that a person has to decide about stops a restart", () => {
  const a = Account.team();
  a.ready(a.orchestrator);
  a.prompt(a.orchestrator, "go");
  const { key } = a.delivery();
  a.must({ type: "unresolved", key });
  assert.match(restartable(a.state, a.orchestrator).error, /ono settle/);
});

test("a project's timers go on while the role is vacant, and wait for whoever holds it next", () => {
  const a = Account.team();
  const timers = () => project(a.state, { projectId: a.projectId }).value.timers.map(({ name, state }) => `${name} ${state}`);
  a.run("projects_timer_set", { projectId: a.projectId, name: "merges", minutes: 45, note: "look" });
  a.end(a.orchestrator);
  assert.deepEqual(timers(), ["merges running"]);
  a.pass(46);
  assert.deepEqual(timers(), ["merges waiting"]);
  a.pass(2000);
  assert.deepEqual(timers(), ["merges waiting"]);
  restart(a);
  const { successor } = restored(a.state, a.orchestrator);
  a.ready(successor);
  // It has left the list once the holder has it.
  const [{ key, mail }] = a.state.inFlight;
  assert.deepEqual([key.session, mail.source.name, timers()], [successor, "merges", ["merges unconfirmed"]]);
});
