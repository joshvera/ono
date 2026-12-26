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

test("a worker that writes to its transcript is reported only once it stops, also after a restart", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], works } = await fast(t);
  await cloud.tool("projects_update", { projectId: project.id, silentAfterMinutes: 20 });
  await works(worker);
  assert.ok(onod.heard.find(({ type }) => type === "hello").features.includes("activity"));
  for (let round = 0; round < 8; round++) {
    await minutes(5);
    onod.say({ type: "activity", host: "mac", sessions: [{ session: worker.session, quietSeconds: 0 }] });
    if (round === 4) await cloud.hibernate();
  }
  assert.deepEqual(signals(boss), []);
  await got(boss, "silent");
  assert.match(boss.texts[0], /\nnothing heard for 2\d minutes in turn /);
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

const alerts = async cloud => (await cloud.stored("mailbox")).filter(({ source }) => source.kind === "stuck");

test("a prompt behind a person's draft is reported once, and goes in when the draft is gone", async t => {
  const all = await fast(t);
  const { worker: cloud, boss, crew: [worker], prompt } = all;
  worker.hasDraft = true;
  await prompt(worker, "fix it");
  await got(boss, "stuck");
  assert.match(boss.texts[0], /\nprompt request-1 has been stuck for \d+ minutes: a person has to look at the tab, which takes no prompt$/);
  await eventually(() => boss.turn !== null, "the turn that took it");
  boss.finish();
  await cloud.hibernate();
  await minutes(12);
  assert.deepEqual(signals(boss), ["stuck"]);
  worker.deleteDraft();
  await eventually(() => worker.pasted.length === 1, "the prompt");
  assert.deepEqual(await cloud.stored("stuck"), []);
});

test("a prompt to a worker that is in a turn is never reported as stuck", async t => {
  const { worker: cloud, boss, crew: [worker], works, prompt } = await fast(t);
  await works(worker);
  await prompt(worker, "next");
  await minutes(15);
  assert.equal((await cloud.stored("stuck")).length, 1);
  assert.deepEqual([await alerts(cloud), boss.texts], [[], []]);
});

test("prompts that wait behind a long turn are reported by the alarm alone, also if the process was dead when they were due", async t => {
  const { worker: cloud, onod, project, boss, crew: [worker], works, prompt } = await fast(t);
  // Only the prompts are to be heard of.
  await cloud.tool("projects_update", { projectId: project.id, silentAfterMinutes: null });
  await works(worker);
  await prompt(worker, "a secret");
  await prompt(worker, "another");
  await cloud.restart();
  await minutes(20);
  assert.deepEqual(boss.texts, []);
  await cloud.connect(onod);
  await got(boss, "waiting");
  assert.match(boss.texts[0], /\n2 prompts wait, the oldest for \d+ minutes, now behind turn \S+: request-1, request-2$/);
  await eventually(() => boss.turn !== null, "the turn that took it");
  boss.finish();
  await minutes(25);
  assert.equal(boss.pasted.length, 1);
  assert.deepEqual(worker.pasted, []);
});

test("a host that dies without a word after a prompt was sent is noticed by the alarm alone", async t => {
  const { worker: cloud, onod, crew: [worker], prompt } = await fast(t);
  // As when a laptop is shut: the socket stays open, and what is sent is lost.
  onod.hear = () => {};
  await prompt(worker, "lost");
  await cloud.stopPings();
  // Asking for the view would look for dead connections too, so only the storage is read.
  await eventually(async () => (await alerts(cloud)).length === 1, "the alert");
  const [{ text, target }] = await alerts(cloud);
  assert.match(text, /\nprompt request-1 has been stuck for \d+ minutes: its host is offline$/);
  assert.ok("orchestratorOf" in target);
  assert.deepEqual(worker.pasted, []);
});

test("the clock of a stuck prompt goes on while the process is dead", async t => {
  const { worker: cloud, onod, boss, crew: [worker], prompt } = await fast(t);
  worker.hasDraft = true;
  await prompt(worker, "fix it");
  await eventually(() => worker.isRefusing, "the refusal");
  await eventually(async () => (await cloud.stored("stuck"))[0]?.cause === "composer", "the clock");
  const [{ since }] = await cloud.stored("stuck");
  await cloud.restart();
  await minutes(6);
  await cloud.connect(onod);
  await got(boss, "stuck");
  const [entry] = await cloud.stored("stuck");
  assert.equal(entry.since, since);
  assert.match(boss.texts[0], /a person has to look at the tab/);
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
