// The Durable Object leaves memory, or its process dies, with something in flight.
import assert from "node:assert/strict";
import { test } from "node:test";
import { acknowledged, eventually, got, team } from "./support/worker.mjs";

test("a link made before a handover survives a restart and still names its turn when the role returns", async t => {
  const { worker: cloud, onod, project, boss, crew: [, next], promote, prompt, submission, works } = await team(t, 2);
  // The attempt is out and unanswered when the role moves to a busy session.
  boss.takes = false;
  const sent = await prompt(boss, "mid-flight");
  await got(boss, "mid-flight");
  await works(next);
  await promote(next);
  const turn = boss.take();
  await eventually(async () => (await cloud.stored("inFlight")).some(pending => pending.turn === turn), "the link on the attempt");
  const { revision } = await cloud.view();

  await cloud.restart();
  assert.deepEqual((await cloud.view()).hosts, [{ id: "mac", online: false }], "no connection survived");
  assert.equal((await cloud.view()).revision, revision);
  onod.links.length = 0; // onod restarted too and reports no link again.
  await cloud.connect(onod);
  boss.finish();
  await eventually(async () => (await cloud.stored("inFlight")).some(({ outcome }) => outcome === "completed"));

  await cloud.restart();
  await cloud.connect(onod);
  await promote(boss);
  await eventually(async () => (await submission(boss, sent)).state === "completed", "the outcome of that turn");
  assert.equal(boss.pasted.length, 1);
  assert.equal((await cloud.tool("projects_get", { projectId: project.id })).project.orchestrator.id, boss.agentId);
});

test("a turn that ended before its link survives a restart: the late link finds the outcome", async t => {
  const { worker: cloud, onod, crew: [worker], prompt, submission } = await team(t);
  worker.takes = false;
  const sent = await prompt(worker, "short");
  await got(worker, "short");
  const say = onod.say.bind(onod);
  onod.say = message => { if (message.type !== "turn_linked") say(message); };
  const turn = worker.take();
  worker.finish("errored");
  await eventually(async () => (await cloud.stored("endedTurns")).length === 1, "the end to be remembered");
  await cloud.restart();
  assert.equal((await cloud.stored("endedTurns")).length, 1);
  onod.say = say;
  assert.ok(onod.links.some(link => link.turn === turn));
  await cloud.connect(onod);
  const { state, error } = await eventually(async () => {
    const now = await submission(worker, sent);
    return now.state === "failed" && now;
  }, "the outcome through the late link");
  assert.deepEqual([state, error.code], ["failed", "errored"]);
  await eventually(async () => (await cloud.stored("endedTurns")).length === 0, "the history to be dropped");
});

test("hibernation keeps the connection, the state and what is in flight", async t => {
  const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  await acknowledged(onod);
  const before = await cloud.view();
  await cloud.hibernate();
  assert.deepEqual(await cloud.view(), before);
  boss.take();
  await eventually(async () => (await cloud.stored("inFlight")).length === 0);
  await cloud.hibernate();
  boss.finish();
  await acknowledged(onod);
  assert.equal(boss.pasted.length, 1);
  assert.deepEqual(onod.closes, []);
});

test("the alarm asks again about a paste that nobody confirmed, also after hibernation", { timeout: 30_000 }, async t => {
  const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
  boss.takes = false;
  worker.work();
  worker.finish();
  await got(boss, "completed");
  await acknowledged(onod);
  // The hook confirms, but the link and the turn never reach the worker.
  onod.receipts.set(boss.pasted[0].attempt, "taken");
  await cloud.hibernate();
  await eventually(async () => (await cloud.stored("inFlight")).length === 0, "the answer to the second question", 15_000);
  assert.equal(onod.heard.filter(({ type }) => type === "deliver").length, 2);
  assert.equal(boss.pasted.length, 1);
});

test("an account from before the rename keeps its orchestrator, its supervision and its waiting mail", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], prompt, works } = await team(t);
  await works(boss);
  await prompt(boss, "for the role, whose coordinator is busy");
  // What the version before stored. Nothing has the new names in its text.
  for (const [from, to] of [['"orchestrator":', '"coordinator":'], ['"orchestratorOf":', '"coordinatorOf":'],
    ['"role":"orchestrator"', '"role":"coordinator"']]) {
    await cloud.sql("UPDATE entries SET value = replace(value, ?, ?)", from, to);
  }
  await cloud.sql("DROP TABLE entries_before_rename");
  await cloud.sql("DELETE FROM meta WHERE key = 'orchestrator-rename'");
  const old = JSON.stringify([await cloud.stored("projects"), await cloud.stored("sessions"), await cloud.stored("mailbox")]);
  assert.match(old, /"coordinator":.*"role":"coordinator".*"coordinatorOf":/);
  assert.doesNotMatch(old, /orchestrator/);

  await cloud.restart();
  const { projects: [shown] } = await cloud.view();
  assert.deepEqual([shown.id, shown.orchestrator, shown.waiting], [project.id, boss.session, 1]);
  await cloud.connect(onod);
  boss.finish();
  await got(boss, "for the role, whose coordinator is busy");
  boss.finish();
  worker.work();
  worker.finish();
  await got(boss, "for the role, whose coordinator is busy", "completed");

  await cloud.restart();
  assert.equal((await cloud.view()).projects[0].orchestrator, boss.session);
});
