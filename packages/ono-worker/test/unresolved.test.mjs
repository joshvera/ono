// The Phase 3 list of RFD 0001's checklist: MCP on one side, a simulated onod on the other, and the
// shipped Worker and Durable Object in between. Here: deliveries nobody can be sure of.
import assert from "node:assert/strict";
import { test } from "node:test";
import { acknowledged, eventually, got, quiet, team } from "./support/worker.mjs";

test("onod dies between the paste and Enter, then the role moves: the old tab stays shut until it is cleared", async t => {
  const { worker: cloud, onod, boss, crew: [worker, next], promote, prompt } = await team(t, 2);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  onod.crash();
  await cloud.connect(onod);
  const [open] = await eventually(async () => {
    const { unresolved } = await cloud.view();
    return unresolved.length === 1 && unresolved;
  }, "the unresolved delivery");
  assert.equal(open.key.session, boss.session);
  assert.match(open.text, /^\[Supervision: completed\]/);
  assert.deepEqual(open.from, { type: "signal", worker: worker.session, kind: "completed" });

  await promote(next);
  await got(next, "completed");
  const [stuck] = await eventually(async () => {
    const { uncleared, unresolved } = await cloud.view();
    return unresolved.length === 0 && uncleared.length === 1 && uncleared;
  }, "the old tab to be dirty");
  assert.deepEqual([stuck.session, stuck.states], [boss.session, ["dirty"]]);

  boss.takes = true;
  await prompt(boss, "after the handover");
  await quiet();
  assert.equal(boss.pasted.length, 1, "a dirty tab takes nothing");
  assert.deepEqual(await cloud.post("/api/clear", stuck.clear), [200]);
  await got(boss, "completed", "after the handover");
  assert.deepEqual((await cloud.view()).uncleared, []);
});

test("another record's block and the turn's outcome both reach a busy orchestrator", async t => {
  const { worker: cloud, boss, crew: [worker] } = await team(t);
  boss.work();
  worker.work();
  worker.block("sub/1");
  worker.finish();
  await eventually(async () => (await cloud.view()).projects[0].waiting === 2, "both signals to wait");
  assert.deepEqual((await cloud.view()).approvals.map(({ session, record, on }) => [session, record, on]),
    [[worker.session, "sub/1", "permission"]]);
  boss.finish();
  await got(boss, "blocked");
  boss.finish();
  await got(boss, "blocked", "completed");
});

test("a waiting block goes only when its own record clears", async t => {
  const { worker: cloud, boss, crew: [worker] } = await team(t);
  const waiting = count => eventually(async () => (await cloud.view()).projects[0].waiting === count, `${count} waiting`);
  boss.work();
  worker.work();
  worker.block("sub/1");
  worker.finish();
  await waiting(2);
  worker.unblock("sub/1");
  await waiting(1);
  assert.deepEqual((await cloud.view()).approvals, []);
  boss.finish();
  await got(boss, "completed");
});

for (const [what, over] of [
  ["its record was unblocked", worker => worker.unblock(null)],
  ["its session ended", worker => worker.end("normal", false)],
]) {
  test(`releasing an unresolved block after ${what} drops it`, async t => {
    const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
    boss.takes = false;
    worker.block(null);
    await got(boss, "blocked");
    onod.crash();
    await cloud.connect(onod);
    const [open] = await eventually(async () => {
      const { unresolved } = await cloud.view();
      return unresolved.length === 1 && unresolved;
    });
    over(worker);
    await eventually(async () => (await cloud.view()).approvals.length === 0);
    assert.deepEqual(await cloud.post("/api/settle", { ...open.key, action: "release" }), [200]);
    const { unresolved, projects: [project], uncleared } = await eventually(async () => {
      const view = await cloud.view();
      return view.uncleared.length === 1 && view;
    });
    assert.deepEqual([unresolved, project.waiting], [[], 0]);
    boss.takes = true;
    await cloud.post("/api/clear", uncleared[0].clear);
    await quiet();
    assert.equal(boss.pasted.length, 1);
  });
}

test("a block still waiting for a session that ended is dropped", async t => {
  const { worker: cloud, boss, crew: [worker] } = await team(t);
  boss.work();
  worker.block(null);
  await eventually(async () => (await cloud.view()).projects[0].waiting === 1);
  worker.end("normal", false);
  await eventually(async () => (await cloud.view()).projects[0].waiting === 0);
  boss.finish();
  await quiet();
  assert.deepEqual(boss.texts, []);
});

test("a session ends with an unresolved delivery: the next orchestrator gets the message", async t => {
  const { worker: cloud, onod, boss, crew: [worker, next], promote, vacancy } = await team(t, 2);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  onod.crash();
  await cloud.connect(onod);
  await eventually(async () => (await cloud.view()).unresolved.length === 1);
  boss.end("normal", false);
  await eventually(vacancy);
  const { unresolved, projects: [project] } = await cloud.view();
  assert.deepEqual([unresolved, project.waiting], [[], 1]);
  await promote(next);
  await got(next, "completed");
});

test("a handover while the host is offline: the message reaches the new orchestrator on another host", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], promote } = await team(t);
  const linux = await cloud.host("linux");
  const { agent } = await cloud.tool("agents_create", {
    idempotencyKey: "create-elsewhere", harness: "codex", workspace: "file://linux/w", projectId: project.id,
  });
  const next = linux.tab(agent.id.slice("linux:".length));
  next.ready();
  await acknowledged(linux);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  onod.crash();
  await cloud.connect(onod);
  await eventually(async () => (await cloud.view()).unresolved.length === 1);
  await cloud.disconnect(onod);
  await promote(next);
  await got(next, "completed");
  assert.deepEqual((await cloud.view()).unresolved, []);
  // onod hears of the settle once it is back, and the tab waits for a person.
  await cloud.connect(onod);
  await eventually(async () => (await cloud.view()).uncleared.length === 1);
  assert.equal(boss.gate.state, "dirty");
});

test("release, clear, and the role comes back: a new attempt, and nothing late about the old one counts", async t => {
  const { worker: cloud, onod, boss, crew: [worker, next], promote, works } = await team(t, 2);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  onod.crash();
  await cloud.connect(onod);
  const [{ key: old }] = await eventually(async () => {
    const { unresolved } = await cloud.view();
    return unresolved.length === 1 && unresolved;
  });
  await works(next);
  await promote(next); // Releases it. next is busy, so it waits.
  const [{ clear }] = await eventually(async () => {
    const { uncleared } = await cloud.view();
    return uncleared.length === 1 && uncleared;
  });
  await cloud.post("/api/clear", clear);
  await eventually(async () => (await cloud.view()).uncleared.length === 0, "the clear to reach the worker");
  boss.takes = true;
  await promote(boss);
  await got(boss, "completed", "completed");
  assert.notEqual(boss.pasted[1].attempt, old.attempt);

  // Late news about the first attempt.
  await acknowledged(onod);
  const before = await cloud.view();
  onod.say({ type: "turn_linked", key: old, turn: "long gone" });
  worker.ready(); // The late link has no ack. Wait for the following event on the same socket.
  await acknowledged(onod);
  assert.deepEqual(await cloud.post("/api/settle", { ...old, action: "resend" }), [409, "stale_attempt"]);
  assert.deepEqual(await cloud.post("/api/clear", clear), [409, "stale_clear"]);
  const { revision: _before, ...was } = before;
  const { revision: _after, ...is } = await cloud.view();
  assert.deepEqual(is, was);
  // Keep boss busy until the handover drops next's own completion. Only boss's new
  // completion should reach next, never the already taken signal about worker.
  next.finish();
  await acknowledged(onod);
  await promote(next);
  const turn = boss.finish();
  await acknowledged(onod);
  await got(next, "completed");
  assert.ok(next.texts[0].endsWith(`\nturn ${turn} completed`), next.texts[0]);
  assert.deepEqual([boss.pasted.length, next.pasted.length], [2, 1]);
});
