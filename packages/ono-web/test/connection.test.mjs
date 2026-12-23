// The life of the one connection, with the network and the clock in the test's hands.
import assert from "node:assert/strict";
import { test } from "node:test";
import { asOf, Connection, SILENCE_MS } from "../src/connection.ts";
import { isStuck } from "../src/attention.ts";
import { submitted, view } from "./support/views.mjs";

const CREDENTIALS = { endpoint: "https://ono.test", token: "secret-token" };
const START = 1_000_000;

/** Every request, each with a stream that the test writes to. */
function network(t) {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: START });
  // Starts elsewhere, so that the two clocks cannot be confused unnoticed.
  let elapsed = 500;
  t.mock.method(performance, "now", () => elapsed);
  const pass = async ms => {
    elapsed += ms;
    t.mock.timers.tick(ms);
    await settle();
  };
  const calls = [];
  const plan = [];
  const request = async (url, init) => {
    const call = { url, init };
    calls.push(call);
    const status = plan.shift() ?? 200;
    if (status === "offline") throw new TypeError("Failed to fetch");
    if (status !== 200) return Response.json({ error: { code: "x" } }, { status });
    const body = new ReadableStream({
      start(controller) {
        call.send = bytes => controller.enqueue(bytes);
        call.write = text => call.send(new TextEncoder().encode(text));
        call.end = () => controller.close();
        init.signal.addEventListener("abort", () => {
          call.aborted = true;
          controller.error(init.signal.reason);
        });
      },
    });
    call.show = value => call.write(`event: view\ndata: ${JSON.stringify(value)}\n\n`);
    return new Response(body, { headers: { "content-type": "text/event-stream" } });
  };
  const connection = new Connection(CREDENTIALS, request);
  t.after(() => connection.stop());
  connection.start();
  return { calls, plan, connection, pass, state: () => connection.snapshot() };
}
const settle = async () => { for (let n = 0; n < 30; n++) await new Promise(resolve => setImmediate(resolve)); };

test("the token goes in the header, never in the URL, and never along a redirect", async t => {
  const { calls: [call] } = network(t);
  await settle();
  assert.equal(call.url, "https://ono.test/api/view/stream");
  assert.equal(call.init.headers.authorization, "Bearer secret-token");
  assert.deepEqual([call.init.redirect, call.init.credentials], ["error", "omit"]);
});

test("each event replaces the view, also when it arrives in pieces", async t => {
  const { calls: [call], state } = network(t);
  await settle();
  call.write(": still here\n\n");
  await settle();
  assert.equal(state().link.type, "connecting", "a comment is not a view");
  const text = `event: view\ndata: ${JSON.stringify(view({ revision: 7, hosts: [{ id: "Zoë", online: true }] }))}\n\n`;
  const bytes = new TextEncoder().encode(text);
  const insideLetter = bytes.indexOf(0xc3) + 1;
  call.send(bytes.slice(0, insideLetter));
  call.send(bytes.slice(insideLetter));
  await settle();
  assert.deepEqual([state().link.type, state().view.revision, state().view.hosts[0].id], ["live", 7, "Zoë"]);
  call.show(view({ revision: 8 }));
  await settle();
  assert.equal(state().view.revision, 8);
});

test("after a break the old view stays, marked with its time, until the first event replaces it whole", async t => {
  const { calls, pass, state } = network(t);
  await settle();
  calls[0].show(view({ revision: 1, uncleared: [submitted("a")] }));
  await settle();
  await pass(5_000);
  calls[0].end();
  await settle();
  assert.deepEqual([state().link.type, state().link.problem.type, state().view.revision], ["waiting", "ended", 1]);
  assert.deepEqual(state().heardAt, { wall: START, tick: 500 });
  await pass(1_000);
  assert.equal(calls.length, 2);
  assert.equal(state().link.type, "connecting");
  calls[1].show(view({ revision: 9 }));
  await settle();
  assert.deepEqual([state().link.type, state().view.revision, state().view.uncleared], ["live", 9, []]);
});

test("the stuck minute goes on across a reconnect, but does not run out while nothing is heard", async t => {
  const { calls, pass, state } = network(t);
  await settle();
  calls[0].show(view({ uncleared: [submitted("a")] }));
  await settle();
  calls[0].end();
  await settle();
  const later = { wall: START + 70_000, tick: 70_500 };
  assert.equal(isStuck(submitted("a"), state().seen, asOf(state(), later)), false);
  await pass(70_000);
  calls[1].show(view({ uncleared: [submitted("a")] }));
  await settle();
  assert.equal(isStuck(submitted("a"), state().seen, asOf(state(), later)), true);
});

test("it waits longer after each failure, up to 30 seconds, and starts small again after a view", async t => {
  const { calls, plan, pass, state } = network(t);
  plan.push(...Array(8).fill("offline"));
  // The first request was made before the plan.
  await settle();
  calls[0].end();
  await settle();
  const waits = [];
  for (let n = 0; n < 9; n++) {
    assert.equal(state().link.type, "waiting");
    waits.push(state().link.retryAt - Date.now());
    await pass(30_000);
  }
  const limits = [2, 4, 8, 16, 30, 30, 30, 30, 30].map(seconds => seconds * 1_000);
  waits.forEach((wait, n) => assert.ok(wait >= limits[n] / 2 && wait <= limits[n], `wait ${n} was ${wait}`));
  calls.at(-1).show(view());
  await settle();
  calls.at(-1).end();
  await settle();
  assert.ok(state().link.retryAt - Date.now() <= 1_000);
});

test("a connection that says nothing for a minute is given up; comments keep it", async t => {
  const { calls, pass, state } = network(t);
  await settle();
  calls[0].show(view());
  await settle();
  for (let n = 0; n < 4; n++) {
    await pass(25_000);
    calls[0].write(": still here\n\n");
    await settle();
  }
  assert.equal(state().link.type, "live");
  await pass(SILENCE_MS);
  assert.deepEqual([state().link.type, state().link.problem.type, calls[0].aborted], ["waiting", "silent", true]);
  assert.deepEqual(state().heardAt, { wall: START + 100_000, tick: 100_500 });
});

test("waking up skips the wait, and replaces a connection that slept", async t => {
  const { calls, connection, state } = network(t);
  await settle();
  calls[0].show(view());
  await settle();
  connection.wake();
  await settle();
  assert.equal(state().link.type, "live", "a fresh connection is left alone");
  // The machine slept: the time of day moved, but no timer ran and no time was counted.
  t.mock.timers.setTime(START + 40_000);
  connection.wake();
  await settle();
  assert.equal(state().link.type, "waiting");
  connection.wake();
  await settle();
  assert.equal(calls.length, 2);
});

for (const [status, refusal] of [[401, "unauthorized"], [403, "forbidden"]]) {
  test(`${status} ends it, and what was shown is taken away`, async t => {
    const { calls, plan, pass, state } = network(t);
    await settle();
    calls[0].show(view());
    await settle();
    plan.push(status);
    calls[0].end();
    await settle();
    await pass(1_000);
    assert.deepEqual(state(), { link: { type: "refused", refusal }, view: null, seen: new Map(), heardAt: null });
    await pass(600_000);
    assert.equal(calls.length, 2, "it does not try again");
  });
}

test("a view that this viewer cannot read is reported, and the last good one stays", async t => {
  const { calls, state } = network(t);
  await settle();
  calls[0].show(view({ revision: 3 }));
  calls[0].show({ ...view(), sessions: 5 });
  await settle();
  assert.equal(state().view.revision, 3);
  assert.deepEqual([state().link.problem.type, state().link.problem.reason], ["incompatible", "view.sessions must be a list"]);
  assert.equal(calls[0].aborted, true);
});

test("a server error is tried again; stopping ends everything", async t => {
  const { calls, plan, connection, pass, state } = network(t);
  await settle();
  plan.push(503);
  calls[0].end();
  await settle();
  await pass(2_000);
  assert.deepEqual(state().link.problem, { type: "http", status: 503 });
  connection.stop();
  await pass(600_000);
  assert.equal(calls.length, 2);
});
