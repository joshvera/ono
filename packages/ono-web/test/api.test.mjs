// What is sent for each decision, and what its answer means.
import assert from "node:assert/strict";
import { test } from "node:test";
import { Api } from "../src/api.ts";

const answering = respond => {
  const calls = [];
  const api = new Api({ endpoint: "https://ono.test", token: "secret-token" }, async (url, init) => {
    calls.push([url, JSON.parse(init.body)]);
    return respond();
  });
  return { api, calls };
};
const clear = { session: "s", hold: "h" };

test("a lost, broken or failed answer is unknown, never a success or a refusal", async () => {
  const cases = [
    () => { throw new TypeError("Failed to fetch"); }, () => new Response("<html>"), () => Response.json({}, { status: 502 }),
    () => Response.json("no", { status: 409 }),
  ];
  for (const respond of cases) assert.deepEqual(await answering(respond).api.clear(clear), { type: "unknown" });
});

test("a refusal says what happened, also with a code that is new", async () => {
  const refusing = code => answering(() => Response.json({ error: { code } }, { status: 409 })).api.clear(clear);
  assert.match((await refusing("stale_clear")).message, /tab changed/);
  assert.match((await refusing("brand_new")).message, /brand_new/);
});

test("a transcript that is not as agreed is no page", async () => {
  const page = structuredContent => answering(() => Response.json({ jsonrpc: "2.0", id: 1, result: { structuredContent } }));
  const good = page({ items: [{ id: "1", kind: "assistant", text: "a", truncated: true }], nextCursor: "c" });
  assert.deepEqual(await good.api.transcript("mac:s", "b"), {
    type: "page", items: [{ id: "1", kind: "assistant", text: "a", isCut: true }], older: "c", isPartial: false,
  });
  assert.deepEqual(good.calls[0][1].params, { name: "agents_history", arguments: { agentId: "mac:s", cursor: "b" } });
  for (const items of [undefined, ["text"], [{ id: "1", kind: "reasoning", text: "a" }], [{ id: "1", kind: "tool", name: "Bash" }]]) {
    assert.deepEqual(await page({ items }).api.transcript("mac:s", null), { type: "unknown" });
  }
});

test("a tool that failed inside a 200 is not a success", async () => {
  const args = { projectId: "p", session: "mac:s", mode: "assign", revision: 3 };
  const tool = body => answering(() => Response.json({ jsonrpc: "2.0", id: 1, ...body }));
  const failed = retry => ({ result: { isError: true, structuredContent: { error: { code: "conflict", message: "Projects changed.", retry } } } });
  assert.deepEqual(await tool(failed("safe")).api.orchestrate(args), { type: "refused", message: "Projects changed." });
  assert.deepEqual(await tool(failed("unknown")).api.orchestrate(args), { type: "unknown" });
  assert.equal((await tool({ error: { code: -32602, message: "x" } }).api.orchestrate(args)).type, "refused");
  assert.deepEqual(await tool({ result: {} }).api.orchestrate(args), { type: "unknown" });
  const works = tool({ result: { structuredContent: { project: {} } } });
  assert.deepEqual(await works.api.orchestrate(args), { type: "done" });
  assert.deepEqual(works.calls[0][1].params, { name: "projects_orchestrate", arguments: args });
});
