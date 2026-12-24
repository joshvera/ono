// RFD 0005 in workerd, with its own alarm. The worker's clock runs 600 times as fast, so that a minute takes 100 ms.
import assert from "node:assert/strict";
import { test } from "node:test";
import { acknowledged, eventually, got, quiet, signals, team } from "./support/worker.mjs";

const MINUTE = 100;
const fast = (t, workers) => team(t, workers, { speed: 60_000 / MINUTE });
const minutes = count => new Promise(resolve => setTimeout(resolve, count * MINUTE));

const setTimer = ({ worker: cloud, project }, name, after, note = "Look at the nightly run.") =>
  cloud.tool("projects_timer_set", { projectId: project.id, name, minutes: after, note });
const timersOf = async ({ worker: cloud, project }) =>
  (await cloud.tool("projects_get", { projectId: project.id })).timers.map(({ name, state }) => `${name} ${state}`);

test("a timer that comes due while the process is dead is given to the orchestrator once", async t => {
  const all = await fast(t);
  const { worker: cloud, onod, boss } = all;
  const { timer, replaced } = await setTimer(all, "ci", 5);
  assert.deepEqual([timer.name, replaced], ["ci", false]);
  // Restarting takes longer than what is left of the five minutes.
  await cloud.restart();
  await minutes(6);
  await cloud.connect(onod);
  await eventually(() => boss.pasted.length > 0, "the timer's message");
  assert.match(boss.texts[0], /^\[Timer: ci\] Due \d{4}-\d\d-\d\d \d\d:\d\d UTC, set 5 minutes before, for the orchestrator of Ono\.\nLook at the nightly run\.$/);
  await eventually(() => boss.turn !== null, "the turn that took it");
  boss.finish();
  await acknowledged(onod);
  await cloud.restart();
  await cloud.connect(onod);
  await quiet();
  assert.equal(boss.pasted.length, 1);
  assert.deepEqual(await timersOf(all), []);
});

test("a timer set by one orchestrator reaches its successor, and a cancelled one reaches nobody", async t => {
  const all = await fast(t);
  const { worker: cloud, project, boss, crew: [next], promote } = all;
  // Long enough that a slow machine gets the cancel in before.
  await setTimer(all, "ci", 20);
  await setTimer(all, "other", 20);
  assert.deepEqual(await cloud.tool("projects_timer_cancel", { projectId: project.id, name: "Other" }), { status: "cancelled" });
  await promote(next);
  await eventually(() => next.pasted.length > 0, "the timer's message");
  await minutes(3);
  assert.deepEqual([boss.pasted.length, next.pasted.length], [0, 1]);
  assert.match(next.texts[0], /^\[Timer: ci\]/);
});

test("a worker that hangs is reported once, and again only after it has done something", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], works } = await fast(t);
  const { project: changed } = await cloud.tool("projects_update", { projectId: project.id, silentAfterMinutes: 5 });
  assert.equal(changed.silentAfterMinutes, 5);
  await works(worker);
  await got(boss, "silent");
  assert.match(boss.texts[0], /\nnothing heard for \d+ minutes in turn .+ \(a long job or a hang\)$/);
  await eventually(() => boss.turn !== null, "the turn that took it");
  boss.finish();
  await cloud.hibernate();
  await minutes(12);
  assert.deepEqual(signals(boss), ["silent"]);
  worker.block(null);
  await got(boss, "silent", "blocked");
  await eventually(() => boss.turn !== null, "the turn that took it");
  boss.finish();
  // Nobody answers for long. That is no silence, but what comes after the answer is.
  await minutes(12);
  assert.deepEqual(signals(boss), ["silent", "blocked"]);
  worker.unblock(null);
  await got(boss, "silent", "blocked", "silent");
});

test("a worker whose host has died is not reported as silent", async t => {
  const { worker: cloud, project, boss, crew: [worker], works } = await fast(t);
  await cloud.tool("projects_update", { projectId: project.id, silentAfterMinutes: 20 });
  await works(worker);
  await cloud.stopPings();
  // Only the alarm can notice, since nothing else happens. Asking for the view would look for dead connections too.
  await minutes(25);
  assert.equal(JSON.stringify(await cloud.stored("hosts")).includes('"online":false'), true, "the alarm came, and noticed");
  assert.deepEqual(await cloud.stored("mailbox"), []);
  assert.deepEqual(boss.texts, []);
});

test("an alarm that fails comes again without another input", async t => {
  const all = await fast(t);
  const { worker: cloud, boss } = all;
  // The runtime itself tries again after 2, 5 and 10 seconds, and gives up after the seventh time.
  await cloud.failAlarms(10);
  await setTimer(all, "ci", 1);
  await eventually(() => boss.pasted.length === 1, "the timer's message after ten failures", 4_000);
});

test("an alarm that the runtime has given up on is set again by the next input", async t => {
  const all = await fast(t);
  const { worker: cloud, boss, project } = all;
  await setTimer(all, "ci", 20);
  await cloud.loseAlarm();
  await minutes(22);
  assert.deepEqual(boss.texts, []);
  assert.deepEqual(await timersOf(all), ["ci running"], "it is overdue, and nothing has come");
  await cloud.tool("projects_update", { projectId: project.id, pinned: true });
  await eventually(() => boss.pasted.length === 1, "the timer's message");
});
