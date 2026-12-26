// The Phase 3 list of RFD 0001's checklist: MCP on one side, a simulated onod on the other, and the
// shipped Worker and Durable Object in between. Here: signals and the orchestrator role.
import assert from "node:assert/strict";
import { test } from "node:test";
import { acknowledged, eventually, got, quiet, team } from "./support/worker.mjs";

test("a worker completes, blocks and crashes: the orchestrator gets each signal once", async t => {
  const { boss, crew: [worker], onod } = await team(t);
  worker.work();
  worker.finish();
  await got(boss, "completed");
  boss.finish();

  worker.work();
  worker.block(null);
  await got(boss, "completed", "blocked");
  boss.finish();

  worker.end("crashed", true);
  await got(boss, "completed", "blocked", "failed");
  boss.finish();
  await acknowledged(onod);
  assert.equal(boss.pasted.length, 3);
  assert.deepEqual(onod.unacknowledged, []);
});

test("events that onod sends again after a reconnect are acknowledged and signal once", async t => {
  const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
  await cloud.disconnect(onod);
  worker.work();
  worker.finish();
  // The first connection breaks before onod sees any acknowledgement, so onod sends all of it twice.
  const hear = onod.hear;
  onod.hear = () => {};
  await cloud.connect(onod);
  await eventually(() => onod.heard.some(({ type }) => type === "ack_event"));
  await cloud.disconnect(onod);
  onod.hear = hear;
  await cloud.connect(onod);
  await got(boss, "completed");
  await acknowledged(onod);
  await quiet();
  assert.equal(boss.pasted.length, 1);
});

test("the orchestrator's tab closes while a worker runs: vacant, and the next orchestrator gets the signal", async t => {
  const { worker: cloud, boss, crew: [worker, next], promote, vacancy } = await team(t, 2);
  worker.work();
  boss.end("normal");
  assert.equal(await eventually(vacancy), "normal");
  worker.finish();
  await eventually(async () => (await cloud.view()).projects[0].waiting === 1, "the signal to wait for the role");
  await promote(next);
  await got(next, "completed");
  assert.equal(await vacancy(), null);
});

test("the connection drops between a delivery and its reply: pasted once", async t => {
  const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
  onod.breakBeforeAnswering = ({ type }) => type === "deliver";
  worker.work();
  worker.finish();
  await got(boss, "completed");
  await cloud.connect(onod);
  await eventually(async () => (await cloud.stored("inFlight")).length === 0, "the attempt to be settled");
  boss.finish();
  await acknowledged(onod);
  await got(boss, "completed");
  assert.deepEqual(await cloud.stored("mailbox"), []);
});

test("another session is promoted before the retry: the new orchestrator gets the message too", async t => {
  const { worker: cloud, onod, boss, crew: [worker, next], promote } = await team(t, 2);
  onod.breakBeforeAnswering = ({ type }) => type === "deliver";
  worker.work();
  worker.finish();
  await got(boss, "completed");
  await promote(next);
  await cloud.connect(onod);
  await got(next, "completed");
  assert.equal(boss.pasted.length, 1);
});

test("a promoted worker is not prompted about itself, and its first signal comes with its new role", async t => {
  const { crew: [worker, other], promote } = await team(t, 2);
  await promote(worker);
  worker.work();
  worker.finish();
  await quiet();
  assert.deepEqual(worker.texts, []);
  other.work();
  other.finish();
  await got(worker, "completed");
  assert.equal(worker.pasted[0].role, "orchestrator");
});

test("instructions for a role reach the host with it, and a handover or an edit sends nobody the other role's", async t => {
  const { worker: cloud, project, boss, crew: [worker, other], promote } = await team(t, 2);
  const told = tab => tab.assignment.instructions;
  const update = fields => cloud.tool("projects_update", { projectId: project.id, ...fields });
  const shown = await update({ orchestratorInstructions: "Merge.", workerInstructions: "Push." });
  assert.deepEqual([shown.project.orchestratorInstructions, shown.project.workerInstructions], ["Merge.", "Push."]);
  await eventually(() => /Merge\.$/.test(told(boss)) && [worker, other].every(tab => /Push\.$/.test(told(tab))), "each role to have its text");

  await promote(worker);
  await eventually(() => worker.assignment.role === "orchestrator" && boss.assignment.role === "worker", "the handover");
  assert.match(told(worker), /^Keep builds green\.\n\n[^]*Merge\.$/);
  assert.doesNotMatch(told(worker), /Push\./);
  assert.equal(told(boss), told(other));
  assert.doesNotMatch(told(boss), /Merge\./);

  const before = [boss, other].map(tab => tab.assignment);
  await update({ orchestratorInstructions: "Merge twice." });
  await eventually(() => /Merge twice\.$/.test(told(worker)), "the new text");
  await quiet();
  assert.deepEqual([boss, other].map(tab => tab.assignment), before);
  // A viewer does not show them.
  assert.doesNotMatch(JSON.stringify((await cloud.view()).projects), /Merge/);
});

test("a completed submission issues a bounded final line, only the current reader can strike it", async t => {
  const { worker: cloud, boss, onod, crew: [worker], prompt } = await team(t);
  boss.work();
  const sent = await prompt(worker, "do it");
  await eventually(() => worker.pasted.length === 1);
  worker.finish();
  await acknowledged(onod);
  const { result } = await cloud.rpc("tools/call", { name: "agents_submission", arguments: {
    agentId: worker.agentId, submissionId: sent.requestId,
  } });
  const record = result.content[0].text.split("\n").at(-1);
  assert.match(record, /^\[ono record\] worker=\S+ turn=\S+ outcome=completed request=request-1 token=\S+$/);
  assert.ok(Buffer.byteLength(record) <= 512);
  assert.equal((await cloud.stored("records")).length, 1);
  assert.equal((await cloud.stored("mailbox")).length, 1);
  onod.say({ type: "received", session: boss.session, record });
  await eventually(async () => (await cloud.stored("mailbox")).length === 0);
});
