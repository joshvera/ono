// The Phase 3 list of RFD 0001's checklist: MCP on one side, a simulated onod on the other, and the
// shipped Worker and Durable Object in between. Here: prompts, cancelling and interrupting.
import assert from "node:assert/strict";
import { test } from "node:test";
import { acknowledged, eventually, got, team } from "./support/worker.mjs";

test("more messages than the mailbox holds, one at a time, to an idle orchestrator: all accepted", async t => {
  const { boss, prompt, submission } = await team(t);
  const LIMIT = 50;
  for (let n = 1; n <= LIMIT + 1; n++) {
    const sent = await prompt(boss, `message ${n}`);
    await eventually(() => boss.pasted.length === n);
    boss.finish();
    await eventually(async () => (await submission(boss, sent)).state === "completed");
  }
  assert.equal(boss.texts.at(-1), `message ${LIMIT + 1}`);
});

test("a full mailbox refuses prompts, never signals", async t => {
  const { worker: cloud, boss, crew: [worker], prompt, works } = await team(t);
  await works(boss);
  for (let n = 1; n <= 50; n++) await prompt(boss, `message ${n}`);
  assert.equal(await cloud.refused("agents_prompt", { agentId: boss.agentId, requestId: "one-too-many", text: "x" }), "busy");
  worker.work();
  worker.finish();
  await eventually(async () => (await cloud.view()).projects[0].waiting === 51);
});

test("interrupt with other mail waiting: the turn ends, then the interrupting prompt comes first", async t => {
  const { boss, prompt, works } = await team(t);
  const turn = await works(boss);
  await prompt(boss, "first");
  await prompt(boss, "second");
  await prompt(boss, "urgent", "interrupt");
  await eventually(() => boss.stopped.includes(turn));
  assert.deepEqual(boss.texts, [], "nothing is typed into a turn that has not stopped");
  boss.finish("interrupted");
  await got(boss, "urgent");
  boss.finish();
  await got(boss, "urgent", "first");
  boss.finish();
  await got(boss, "urgent", "first", "second");
});

test("cancel removes a waiting prompt, and neither a delivered one that is over nor an unconfirmed one", async t => {
  const { worker: cloud, onod, boss, prompt, submission, works } = await team(t);
  const cancel = ({ requestId }) => cloud.tool("agents_cancel", { agentId: boss.agentId, submissionId: requestId })
    .then(({ stopped, status }) => [stopped, status]);
  const over = await prompt(boss, "over");
  await got(boss, "over");
  boss.finish();
  await eventually(async () => (await submission(boss, over)).state === "completed");

  // A person's own turn runs. No cancel may stop it.
  const theirs = await works(boss);
  const waiting = await prompt(boss, "waiting");
  assert.deepEqual(await cancel(waiting), [true, "cancelled"]);
  assert.equal((await submission(boss, waiting)).state, "cancelled");
  assert.deepEqual(await cancel(over), [false, "already_over"]);
  assert.deepEqual(boss.stopped, []);
  assert.equal(boss.turn, theirs);
  boss.finish();

  boss.takes = false;
  const lost = await prompt(boss, "lost");
  await got(boss, "over", "lost");
  onod.crash();
  await cloud.connect(onod);
  await eventually(async () => (await cloud.view()).unresolved.length === 1);
  assert.deepEqual(await cancel(lost), [false, "unconfirmed"]);
  assert.equal((await submission(boss, lost)).error.code, "unconfirmed");
  assert.deepEqual(boss.stopped, []);
});

test("cancel stops the turn that took a prompt, and says what onod answered", async t => {
  const { worker: cloud, boss, crew: [worker], prompt } = await team(t);
  const sent = await prompt(worker, "go");
  await got(worker, "go");
  await eventually(async () => (await cloud.stored("submissions")).some(({ turn }) => turn === worker.turn));
  const { stopped, status } = await cloud.tool("agents_cancel", { agentId: worker.agentId, submissionId: sent.requestId });
  assert.deepEqual([stopped, status], [true, "sent"]);
  assert.deepEqual(worker.stopped, [worker.turn]);
  const { stops } = await cloud.view();
  assert.deepEqual(stops.map(({ turn, result }) => [turn, result]), [[worker.turn, "sent"]]);
  worker.finish("interrupted");
  await got(boss, "failed");
  assert.deepEqual((await cloud.view()).stops, []);
});

test("a cancel beside background jobs says at once that there is nothing to stop", async t => {
  const { worker: cloud, onod, crew: [worker], works } = await team(t);
  await works(worker);
  worker.ready();
  await acknowledged(onod);
  const since = Date.now();
  const { stopped, status } = await cloud.tool("agents_cancel", { agentId: worker.agentId });
  assert.deepEqual([stopped, status], [false, "unavailable"]);
  // It would wait for 10 seconds for an answer that nobody was asked for.
  assert.ok(Date.now() - since < 5_000);
  assert.deepEqual(worker.stopped, []);
  await cloud.disconnect(onod);
  assert.equal(await cloud.refused("agents_cancel", { agentId: worker.agentId }), "agentUnavailable");
});

test("a prompt for an offline host waits and is delivered when the host is back", async t => {
  const { worker: cloud, onod, crew: [worker], prompt, submission } = await team(t);
  await cloud.disconnect(onod);
  const sent = await prompt(worker, "when you are back");
  assert.equal(sent.state, "queued");
  assert.equal(await cloud.refused("agents_prompt", {
    agentId: worker.agentId, requestId: "right-now", text: "x", delivery: "turn",
  }), "agentUnavailable");
  await cloud.connect(onod);
  await got(worker, "when you are back");
  worker.finish();
  await eventually(async () => (await submission(worker, sent)).state === "completed");
});
