// Transcripts: a host reads them for one answer, on a connection that supervision never notices.
import assert from "node:assert/strict";
import { test } from "node:test";
import { claims } from "./support/cloudflare-access.mjs";
import { heard, said, Transcripts } from "./support/transcripts.mjs";
import { eventually, got, quiet, team, tokenOf, Worker } from "./support/worker.mjs";

/** Text that may only be in the answer. */
const CANARY = "canary-of-the-transcript";
const call = (cloud, args, { role = "mcp", account = "vera", ...init } = {}) => cloud.fetch("/mcp", {
  method: "POST", ...(init.headers ? {} : { token: tokenOf(account, role) }), ...init,
  body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/call", params: { name: "agents_history", arguments: args } }),
});
/** The page, or the code of the refusal. */
const read = async (...args) => {
  const response = await call(...args);
  assert.equal(response.status, 200);
  assert.equal(response.headers.get("ono-recheck"), null);
  const { result: { isError, structuredContent } } = await response.json();
  return isError ? structuredContent.error.code : structuredContent;
};
const isOnline = async cloud => (await cloud.view()).hosts[0].online;

test("a page goes from the host to whoever asked, and is kept nowhere", async t => {
  const { worker: cloud, onod, crew: [worker, other], prompt } = await team(t, 2);
  const { requestId } = await prompt(worker, "Look");
  await got(worker, "Look");
  const [{ key: { message }, turn }] = onod.links;
  const host = await Transcripts.open(cloud, worker.agentId);
  const args = { agentId: worker.agentId, turnId: turn, from: "start", cursor: "c1", limit: 3 };
  const answered = read(cloud, args);
  const { id, ...asked } = await host.request();
  assert.deepEqual(asked, { type: "read", reader: "mcp", session: worker.session, turn, from: "start", cursor: "c1", limit: 3 });
  const items = [
    said("1", "user", "Look", { turn, message }), { id: "2", turn, message: null, kind: "tool", name: "Bash", status: "error" },
    said("3", "assistant", CANARY, { turn, truncated: true }),
  ];
  host.page({ id }, items, { cursor: "c2", partial: true });
  assert.deepEqual(await answered, {
    items: [
      { id: "1", turnId: turn, submissionId: `mac:${requestId}`, kind: "user", text: "Look" },
      { id: "2", turnId: turn, kind: "tool", name: "Bash", status: "error" },
      { id: "3", turnId: turn, kind: "assistant", text: CANARY, truncated: true },
    ], nextCursor: "c2", partial: true,
  });

  // The submission is not one of another agent.
  const elsewhere = read(cloud, { agentId: other.agentId }, { role: "viewer" });
  const request = await host.request(1);
  assert.deepEqual([request.reader, request.turn, request.from, request.cursor, request.limit], ["viewer", null, "end", null, 50]);
  host.page(request, [said("1", "user", "Look", { message })]);
  assert.deepEqual(await elsewhere, { items: [{ id: "1", kind: "user", text: "Look" }] });

  assert.ok(!JSON.stringify(await cloud.view()).includes(CANARY));
  assert.ok(!JSON.stringify(await cloud.everything()).includes(CANARY));
});

test("only the host's own token opens the connection", async t => {
  const cloud = await Worker.start(t);
  const open = async (path, token, headers = { upgrade: "websocket" }) => (await cloud.fetch(path, { token, headers })).status;
  assert.equal(await open("/api/hosts/mac/history", tokenOf("vera", "host", "linux")), 403);
  assert.equal(await open("/api/hosts/mac/history", tokenOf("vera", "viewer")), 403);
  assert.equal(await open("/api/hosts/mac/history", tokenOf("vera", "mcp")), 403);
  assert.equal(await open("/api/hosts/mac/history", "nobody's"), 401);
  assert.equal(await open("/api/hosts/mac/history", tokenOf("vera", "host", "mac"), {}), 426);
});

test("a host says who may read, for each kind of reader, also after the worker has slept", async t => {
  const { worker: cloud, crew: [{ agentId }] } = await team(t);
  assert.equal(await read(cloud, { agentId }), "agentUnavailable", "no connection for it");
  const host = await Transcripts.open(cloud, null, { readers: null });
  assert.equal(await read(cloud, { agentId }), "agentUnavailable", "it has said nothing yet");
  for (const allowed of ["viewer", "mcp"]) {
    host.hello({ viewer: allowed === "viewer", mcp: allowed === "mcp" });
    for (const role of ["viewer", "mcp"]) {
      await heard(args => read(cloud, { agentId, ...args }, { role }), role === allowed ? "staleCursor" : "forbidden");
    }
    await cloud.hibernate();
    for (const role of ["viewer", "mcp"]) {
      const count = host.asked.length;
      const answered = read(cloud, { agentId }, { role });
      if (role === allowed) host.page(await host.request(count), []);
      assert.deepEqual(await answered, role === allowed ? { items: [] } : "forbidden");
      assert.equal(host.asked.length, count + (role === allowed ? 1 : 0));
    }
  }
  assert.equal(await isOnline(cloud), true);
});

test("a machine that is away, one without the connection and one with transcripts off are told apart", async t => {
  const { worker: cloud, onod, crew: [{ agentId }] } = await team(t);
  const why = async () => {
    const { result: { structuredContent: { error } } } = await (await call(cloud, { agentId })).json();
    return [error.code, error.message];
  };
  const [code, message] = await why();
  assert.equal(code, "agentUnavailable");
  assert.match(message, /is online, but has no connection for transcripts/);

  // Both readers off, as onod says it.
  const host = await Transcripts.open(cloud, null, { readers: null });
  host.hello({ viewer: false, mcp: false });
  await eventually(async () => /turned off/.test((await why())[1]), "the hello");
  assert.equal((await why())[0], "forbidden");

  // The connection goes during a read, and the machine stays.
  host.hello({ viewer: true, mcp: true });
  await heard(args => read(cloud, { agentId, ...args }), "staleCursor");
  const cut = why();
  await host.request(host.asked.length);
  host.close();
  assert.match((await cut)[1], /is online, but has no connection/);
  assert.match((await why())[1], /is online, but has no connection/);
  await cloud.disconnect(onod);
  assert.deepEqual(await why(), ["agentUnavailable", "The agent's machine is offline."]);
});

test("each refusal of the host has its own code", async t => {
  const { worker: cloud, crew: [{ agentId }] } = await team(t);
  const host = await Transcripts.open(cloud, agentId);
  const codes = {
    busy: "busy", pending: "historyPending", turn_unmapped: "turnUnmapped", stale_cursor: "staleCursor", denied: "forbidden",
    unsupported: "unsupported", too_large: "limitExceeded",
  };
  for (const [reason, code] of Object.entries(codes)) {
    const answered = read(cloud, { agentId });
    host.refuse(await host.request(host.asked.length), reason);
    assert.equal(await answered, code);
  }
  const count = host.asked.length;
  assert.equal(await read(cloud, { agentId, cursor: "x".repeat(513) }), "staleCursor");
  assert.equal(await read(cloud, { agentId: "mac:nobody" }), "unknownAgent");
  assert.equal(host.asked.length, count, "the host hears nothing of these");
});

test("an answer counts for its own request on its own host only, and for five seconds", async t => {
  const { worker: cloud, crew: [{ agentId }] } = await team(t);
  const host = await Transcripts.open(cloud, agentId);
  const stranger = await Transcripts.open(cloud, null, { host: "linux" });
  const [first, second] = [read(cloud, { agentId }), read(cloud, { agentId })];
  await host.request(1);
  const [one, two] = host.asked;
  stranger.page(one, [said("1", "user", "another host's")]);
  host.page({ id: "invented" }, [said("1", "user", "nobody's")]);
  await quiet();
  host.page(two, [said("1", "user", "two")]);
  host.page(one, [said("1", "user", "one")]);
  const texts = (await Promise.all([first, second])).map(({ items }) => items[0].text);
  assert.deepEqual(texts.toSorted(), ["one", "two"]);

  const began = Date.now();
  const late = read(cloud, { agentId });
  const request = await host.request(2);
  assert.equal(await late, "agentUnavailable");
  const waited = Date.now() - began;
  assert.ok(waited > 4_500 && waited < 8_000, `${waited} ms`);
  const next = read(cloud, { agentId });
  host.page(request, [said("1", "user", "too late")]);
  host.page(await host.request(3), [said("1", "user", "in time")]);
  assert.equal((await next).items[0].text, "in time");
});

test("supervision does not notice that the connection comes, breaks, or hangs", async t => {
  const { worker: cloud, onod, boss, crew: [worker] } = await team(t);
  const { agentId } = worker;
  const signal = async count => {
    worker.work();
    worker.finish();
    await eventually(() => boss.texts.length === count, `${count} signals`);
    boss.finish();
  };
  await signal(1);
  const first = await Transcripts.open(cloud, agentId);
  const lost = read(cloud, { agentId });
  await first.request();
  await signal(2);

  // The same host connects again. Its requests are not asked again.
  const second = await Transcripts.open(cloud, agentId);
  assert.equal(await lost, "agentUnavailable");
  await eventually(() => first.closes.length > 0);
  assert.deepEqual([first.closes, second.asked], [[4409], []]);
  await signal(3);

  const broken = read(cloud, { agentId });
  await second.request();
  second.say("not JSON");
  assert.equal(await broken, "agentUnavailable");
  await eventually(() => second.closes.length > 0);
  assert.deepEqual(second.closes, [4400]);

  const third = await Transcripts.open(cloud, agentId);
  const cut = read(cloud, { agentId });
  await third.request();
  third.close();
  assert.equal(await cut, "agentUnavailable");
  await signal(4);
  assert.equal(await isOnline(cloud), true);
  assert.deepEqual(onod.closes, []);

  // And the other way round: a control connection that goes leaves this one alone.
  const fourth = await Transcripts.open(cloud, agentId);
  await cloud.disconnect(onod);
  const page = read(cloud, { agentId });
  fourth.page(await fourth.request(), []);
  assert.deepEqual(await page, { items: [] });
});

test("nothing is shown if the agent was erased or the host changed its mind during the read", async t => {
  const { worker: cloud, crew: [erased, { agentId }] } = await team(t, 2);
  const host = await Transcripts.open(cloud, agentId);
  const first = read(cloud, { agentId: erased.agentId });
  const request = await host.request();
  await cloud.tool("agents_delete", { agentId: erased.agentId, mode: "erase" });
  await eventually(async () => !(await cloud.stored("sessions")).some(row => JSON.stringify(row).includes(erased.session)), "the agent to be erased");
  host.page(request, [said("1", "user", CANARY)]);
  assert.equal(await first, "unknownAgent");

  const [mcp, viewer] = [read(cloud, { agentId }), read(cloud, { agentId }, { role: "viewer" })];
  await host.request(2);
  host.hello({ viewer: true, mcp: false });
  for (const asked of host.asked.slice(1)) host.page(asked, [said("1", "user", CANARY)]);
  assert.equal(await mcp, "forbidden");
  assert.equal((await viewer).items.length, 1);
});

test("a sign-in that expires during the read gets no text", async t => {
  const { worker: cloud, crew: [{ agentId }] } = await team(t);
  const host = await Transcripts.open(cloud, agentId);
  const signedIn = seconds => {
    const now = Math.floor(Date.now() / 1_000);
    return { headers: { "cf-access-jwt-assertion": Worker.signer.sign(claims({ exp: now + seconds })) } };
  };
  const still = call(cloud, { agentId }, signedIn(60));
  host.page(await host.request(), [said("1", "user", CANARY)]);
  const answer = await still;
  assert.equal(answer.status, 200);
  assert.equal(answer.headers.get("ono-recheck"), null);
  assert.match(await answer.text(), new RegExp(CANARY));

  const expiring = signedIn(2);
  const over = call(cloud, { agentId }, expiring);
  const request = await host.request(1);
  await eventually(async () => (await cloud.fetch("/api/view", expiring)).status === 401, "the sign-in to be over");
  host.page(request, [said("1", "user", CANARY)]);
  const refused = await over;
  assert.equal(refused.status, 401);
  assert.doesNotMatch(await refused.text(), new RegExp(CANARY));
});
