// Recovery of deliveries without a person, or with one answer: through the shipped worker, with a simulated onod.
import assert from "node:assert/strict";
import { test } from "node:test";
import { parseHostMessage, sessionsOf } from "../src/protocol.ts";
import { acknowledged, eventually, got, quiet, team } from "./support/worker.mjs";

/** A prompt that onod typed and gave up on. */
async function lose({ worker: cloud, onod, prompt }, tab, text) {
  tab.takes = false;
  const sent = await prompt(tab, text);
  await eventually(() => tab.texts.at(-1) === text);
  onod.crash();
  await cloud.connect(onod);
  tab.takes = true;
  const [open] = await eventually(async () => {
    const { unresolved } = await cloud.view();
    return unresolved.length === 1 && unresolved;
  }, "the unresolved delivery");
  return { sent, open };
}
const settle = async (cloud, { key, seen }, action) =>
  assert.deepEqual(await cloud.post("/api/settle", { ...key, action, seen }), [200]);

test("a prompt that is taken late delivers its message without a person", async t => {
  const run = await team(t);
  const { worker: cloud, onod, crew: [worker], submission } = run;
  const { sent, open } = await lose(run, worker, "one");
  assert.equal((await submission(worker, sent)).error.code, "unconfirmed");
  worker.takeLate(open.key);
  await eventually(async () => (await cloud.view()).unresolved.length === 0, "the message to be delivered");
  assert.equal((await submission(worker, sent)).error.code, "not_linked", "delivered, though nobody saw its turn");
  assert.ok(onod.heard.some(({ type, key }) => type === "confirm" && key.attempt === open.key.attempt));
  await quiet();
  assert.deepEqual(worker.texts, ["one"]);
});

test("the view says which event it shows and whether a turn has run since, and the resend carries that number", async t => {
  const run = await team(t);
  const { worker: cloud, onod, crew: [worker] } = run;
  const { open } = await lose(run, worker, "one");
  assert.equal(open.hasTurnSince, false);
  worker.work();
  worker.finish();
  await acknowledged(onod);
  const [later] = (await cloud.view()).unresolved;
  assert.equal(later.hasTurnSince, true);
  assert.ok(later.seen > open.seen);
  // The page was some events behind.
  await settle(cloud, open, "resend");
  await eventually(() => worker.gate.state === "dirty");
  worker.freeItself();
  await got(worker, "one", "one");
  assert.deepEqual(worker.pasted.map(({ seen }) => seen), [undefined, open.seen]);
});

test("mail that waits for a composer or an agent is shown with its start, and only while it waits", async t => {
  const { worker: cloud, onod, crew: [worker], prompt } = await team(t);
  const waits = async () => (await cloud.view()).waits.map(({ session, reason }) => [session, reason]);
  onod.say({ type: "composer_refusal", session: worker.session, refused: true });
  await quiet();
  assert.deepEqual(await waits(), [], "nothing waits for that tab");
  onod.say({ type: "composer_refusal", session: worker.session, refused: false });

  worker.hasDraft = true;
  await prompt(worker, "one");
  await eventually(async () => (await waits()).length === 1, "the refusal");
  assert.deepEqual(await waits(), [[worker.session, "composer"]]);
  const [{ since }] = (await cloud.view()).waits;
  await cloud.connect(onod);
  await quiet();
  assert.equal((await cloud.view()).waits[0].since, since, "a reconnect does not start it again");
  worker.takes = false;
  worker.deleteDraft();
  await got(worker, "one");
  await eventually(async () => (await waits())[0]?.[1] === "typing", "the typing");
  worker.take();
  await eventually(async () => (await waits()).length === 0, "nothing to wait");
});

test("a clear that fails is shown, and the next one frees the tab", async t => {
  const run = await team(t);
  const { worker: cloud, crew: [worker] } = run;
  const { open } = await lose(run, worker, "one");
  await settle(cloud, open, "read");
  const shown = async () => (await cloud.view()).uncleared[0];
  await eventually(shown);
  const { clear, failed } = await shown();
  assert.deepEqual([clear, failed], [{ session: worker.session, attempt: open.key.attempt, state: "dirty" }, false]);
  worker.isStubborn = true;
  assert.deepEqual(await cloud.post("/api/clear", clear), [200]);
  await eventually(async () => (await shown()).failed, "the failure");
  assert.equal((await shown()).clearing, false);
  assert.deepEqual(await cloud.post("/api/clear", { ...clear, state: "submitted" }), [409, "stale_clear"]);
  worker.isStubborn = false;
  assert.deepEqual(await cloud.post("/api/clear", clear), [200]);
  await eventually(async () => (await shown()) === undefined, "the tab to be free");
});

test("a list of refusals from another host closes the connection", async t => {
  const { worker: cloud, onod } = await team(t);
  onod.say({ type: "composer_refusals", host: "linux", sessions: [] });
  await eventually(() => onod.closes.includes(4403));
  assert.deepEqual((await cloud.view()).hosts, [{ id: "mac", online: false }]);
});

test("a decision whose seen is no event number is refused", async t => {
  const run = await team(t);
  const { worker: cloud, crew: [worker] } = run;
  const { open: { key } } = await lose(run, worker, "one");
  for (const seen of [-1, 1.5, "3", null]) {
    assert.deepEqual(await cloud.post("/api/settle", { ...key, action: "resend", seen }), [400, "invalid_request"], String(seen));
  }
  assert.equal((await cloud.view()).unresolved.length, 1);
});

test("every new report is read as it was sent, and speaks for its own session", () => {
  const key = { message: "m", session: "s", attempt: "a" };
  const dirty = { session: "s", attempt: "a", state: "dirty" };
  for (const [message, sessions] of [
    [{ type: "taken", key }, ["s"]],
    [{ type: "clear_failed", key: dirty }, ["s"]],
    [{ type: "clear_failed", key: { ...dirty, hold: "h" } }, ["s"]],
    [{ type: "composer_refusal", session: "s", refused: true }, ["s"]],
    [{ type: "composer_refusals", host: "mac", sessions: ["s"] }, []],
    [{ type: "reply", key, result: { type: "busy", state: "composer" } }, ["s"]],
    [{ type: "event", event: { id: "e", session: "s", sequence: 1, event: { type: "gap" } } }, ["s"]],
  ]) {
    assert.deepEqual(parseHostMessage(JSON.stringify(message)), message);
    assert.deepEqual(sessionsOf(message), sessions);
  }
});
