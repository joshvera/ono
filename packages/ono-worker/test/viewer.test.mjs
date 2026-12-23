// What ono-web and an MCP client see.
import assert from "node:assert/strict";
import { test } from "node:test";
import { eventually, got, team, tokenOf, Worker } from "./support/worker.mjs";

const viewer = tokenOf("vera", "viewer");

/** The complete views of a stream, one after the other. */
async function* views(response) {
  let text = "";
  for await (const chunk of response.body.pipeThrough(new TextDecoderStream())) {
    text += chunk;
    for (let end = text.indexOf("\n\n"); end >= 0; end = text.indexOf("\n\n")) {
      const data = /^data: (.*)$/m.exec(text.slice(0, end))?.[1];
      text = text.slice(end + 2);
      if (data) yield JSON.parse(data);
    }
  }
}

async function until(stream, matches) {
  while (true) {
    const { value, done } = await stream.next();
    assert.equal(done, false, "the stream ended");
    if (matches(value)) return value;
  }
}

test("the view names projects, sessions and roles, and holds no digest", async t => {
  const { worker: cloud, project, boss, crew: [worker] } = await team(t);
  const view = await cloud.view();
  const [shown] = view.projects;
  assert.deepEqual([shown.id, shown.name, shown.orchestrator, shown.vacancyReason, shown.waiting],
    [project.id, "Ono", boss.session, null, 0]);
  assert.deepEqual(view.sessions.map(({ agentId, name, role, status, projectId }) => [agentId, name, role, status, projectId]), [
    [boss.agentId, "boss", "orchestrator", "idle", project.id], [worker.agentId, "worker1", "worker", "idle", project.id],
  ]);
  assert.doesNotMatch(JSON.stringify(view), /digest/);
});

test("the stream sends a whole view at once and again after each change, across a vacancy", async t => {
  const { worker: cloud, boss, crew: [worker] } = await team(t);
  const response = await cloud.fetch("/api/view/stream", { token: viewer });
  assert.equal(response.headers.get("content-type"), "text/event-stream");
  const stream = views(response);
  assert.deepEqual((await stream.next()).value, await cloud.view());
  worker.block(null, "Run rm?");
  const asking = await until(stream, ({ approvals }) => approvals.length === 1);
  assert.equal(asking.approvals[0].on, "Run rm?");
  boss.end("crashed");
  const vacant = await until(stream, ({ projects: [project] }) => project.orchestrator === null);
  assert.equal(vacant.projects[0].vacancyReason, "crashed");
  await stream.return();
});

test("read settles an unresolved message, resend types it again once the tab is clear", async t => {
  const { worker: cloud, onod, crew: [worker], prompt, submission } = await team(t);
  const lose = async text => {
    worker.takes = false;
    const sent = await prompt(worker, text);
    await eventually(() => worker.texts.at(-1) === text);
    onod.crash();
    await cloud.connect(onod);
    worker.takes = true;
    const [{ key }] = await eventually(async () => {
      const { unresolved } = await cloud.view();
      return unresolved.length === 1 && unresolved;
    });
    return { sent, key };
  };
  const clear = async () => {
    const [{ clear: body }] = await eventually(async () => {
      const { uncleared } = await cloud.view();
      return uncleared.length === 1 && uncleared;
    });
    assert.deepEqual(await cloud.post("/api/clear", body), [200]);
  };

  const first = await lose("one");
  assert.deepEqual(await cloud.post("/api/settle", { ...first.key, action: "read" }), [200]);
  await clear();
  await eventually(async () => (await cloud.view()).uncleared.length === 0);
  assert.deepEqual(worker.texts, ["one"]);

  const second = await lose("two");
  assert.deepEqual(await cloud.post("/api/settle", { ...second.key, action: "resend" }), [200]);
  await clear();
  await got(worker, "one", "two", "two");
  worker.finish();
  await eventually(async () => (await submission(worker, second.sent)).state === "completed");
  assert.deepEqual(await cloud.post("/api/settle", { ...second.key, action: "read" }), [409, "stale_attempt"]);
});

test("a decision that makes no sense is refused", async t => {
  const cloud = await Worker.start(t);
  assert.deepEqual(await cloud.post("/api/settle", { message: "m", session: "s", attempt: "a", action: "retry" }), [400, "invalid_request"]);
  assert.deepEqual(await cloud.post("/api/clear", { session: "s" }), [400, "invalid_request"]);
  assert.deepEqual(await cloud.post("/api/clear", { session: "s", hold: "h" }), [404, "not_found"]);
  assert.deepEqual(await cloud.post("/api/questions/none", { action: "accept" }), [409, "already_answered"]);
  assert.deepEqual(await cloud.post("/api/nothing", {}), [404, "not_found"]);
});

test("a question is answered once, by a viewer or on the host, and then taken down", async t => {
  const cloud = await Worker.start(t);
  const onod = await cloud.host();
  const ask = args => cloud.tool("elicitation_create", { message: "Ship it?", ...args });
  const open = () => eventually(async () => (await cloud.view()).questions[0]);

  const first = ask({ requestedSchema: { type: "object", properties: { why: { type: "string" } } } });
  const { request, message, mode } = await open();
  assert.deepEqual([message, mode], ["Ship it?", "form"]);
  assert.deepEqual(await cloud.post(`/api/questions/${request}`, { action: "accept", content: { why: "tested" } }), [200]);
  assert.deepEqual(await first, { action: "accept", content: { why: "tested" } });
  await eventually(() => onod.heard.some(({ type, request: id }) => type === "elicit_closed" && id === request));
  assert.deepEqual((await cloud.view()).questions, []);

  const second = ask({});
  await open();
  const asked = await eventually(() => onod.heard.findLast(({ type }) => type === "elicit"));
  assert.notEqual(asked.request, request);
  onod.say({ type: "elicit_result", request: asked.request, answer: { action: "decline" } });
  assert.deepEqual(await second, { action: "decline" });
  assert.deepEqual(await cloud.post(`/api/questions/${asked.request}`, { action: "accept" }), [409, "already_answered"]);

  assert.deepEqual(await ask({ timeoutMs: 1_000 }), { action: "cancel" });
});

test("MCP: handshake, tool list, notifications and errors", async t => {
  const cloud = await Worker.start(t);
  const initialize = async protocolVersion =>
    (await cloud.rpc("initialize", { protocolVersion, capabilities: {}, clientInfo: { name: "t", version: "1" } })).result;
  assert.equal((await initialize("2025-06-18")).protocolVersion, "2025-06-18");
  assert.equal((await initialize("1999-01-01")).protocolVersion, "2025-11-25");
  assert.ok((await initialize("2025-06-18")).capabilities.tools);
  const { result: { tools } } = await cloud.rpc("tools/list");
  assert.ok(tools.some(({ name }) => name === "agents_prompt"));
  assert.equal((await cloud.rpc("tools/call", { name: "timers_list" })).error.code, -32602);
  assert.equal((await cloud.rpc("resources/list")).error.code, -32601);

  const send = (body, headers, method = "POST") =>
    cloud.fetch("/mcp", { method, token: tokenOf("vera", "mcp"), headers, ...(method === "POST" ? { body } : {}) });
  assert.equal((await send('{"jsonrpc":"2.0","method":"notifications/initialized"}')).status, 202);
  assert.equal((await send("{")).status, 400);
  assert.equal((await send("[]")).status, 400);
  assert.equal((await send('{"jsonrpc":"2.0","id":1,"method":"ping"}', { "mcp-protocol-version": "1999-01-01" })).status, 400);
  assert.equal((await send(null, {}, "GET")).status, 405);
});

test("tools that need transcripts say so", async t => {
  const { worker: cloud, project, boss } = await team(t);
  assert.equal(await cloud.refused("agents_history", { agentId: boss.agentId }), "unsupported");
  assert.equal(await cloud.refused("projects_usage", { projectId: project.id }), "invalid_argument");
  assert.equal(await cloud.refused("agents_models", { agentId: boss.agentId }), "invalid_argument");
});
