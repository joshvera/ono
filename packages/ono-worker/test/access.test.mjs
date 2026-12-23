// Who gets in, and to what.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { authenticate, introduce, introduced, parseAccess } from "../src/access.ts";
import { eventually, tokenOf, WEB, Worker } from "./support/worker.mjs";

const mcp = tokenOf("vera", "mcp");
const viewer = tokenOf("vera", "viewer");
const mac = tokenOf("vera", "host", "mac");

test("every path refuses a missing or wrong token, before any account is looked at", async t => {
  const cloud = await Worker.start(t);
  for (const headers of [{}, { authorization: "Bearer nonsense" }, { authorization: `Basic ${mcp}` }, { authorization: `Bearer ${mcp}x` }]) {
    for (const path of ["/mcp", "/api/view", "/api/view/stream", "/api/settle", "/api/hosts/mac/ws", "/"]) {
      const response = await cloud.fetch(path, { headers });
      assert.equal(response.status, 401, `${path} with ${JSON.stringify(headers)}`);
      assert.equal(response.headers.get("www-authenticate"), "Bearer");
    }
  }
  assert.equal((await cloud.fetch(`/api/view?token=${viewer}`)).status, 401, "no token in a URL");
});

test("a token opens only what its role needs", async t => {
  const cloud = await Worker.start(t);
  const status = async (path, token, init) => (await cloud.fetch(path, { token, ...init })).status;
  const post = { method: "POST", body: "{}" };
  // An agent has the MCP token. What only a person may decide is out of its reach.
  for (const [path, init] of [["/api/view"], ["/api/view/stream"], ["/api/settle", post], ["/api/clear", post], ["/api/questions/q", post]]) {
    assert.equal(await status(path, mcp, init), 403, path);
    assert.equal(await status(path, mac, init), 403, path);
  }
  assert.equal(await status("/mcp", mac, post), 403);
  assert.equal(await status("/api/view", viewer), 200);
  assert.equal((await cloud.rpc("ping", {}, viewer)).result !== undefined, true);
  for (const token of [mcp, viewer, tokenOf("vera", "host", "linux")]) {
    assert.equal((await cloud.socket("mac", token)).status, 403, "only the host's own token links it");
  }
  assert.equal(await status("/api/hosts/mac/ws", mac), 426);
});

test("an account never sees or changes another's, even with its IDs", async t => {
  const cloud = await Worker.start(t);
  const onod = await cloud.host("mac");
  const { project } = await cloud.tool("projects_create", { name: "Secret" });
  const { agent } = await cloud.tool("agents_create", {
    idempotencyKey: "create-one", harness: "codex", workspace: "file://mac/w", projectId: project.id,
  });
  assert.deepEqual((await cloud.tool("projects_list", {}, "other")).projects, []);
  assert.deepEqual((await cloud.tool("hosts_list", {}, "other")).hosts, []);
  assert.equal(await cloud.refused("projects_get", { projectId: project.id }, "other"), "not_found");
  assert.equal(await cloud.refused("agents_get", { agentId: agent.id }, "other"), "unknownAgent");
  assert.equal(await cloud.refused("agents_delete", { agentId: agent.id, mode: "erase" }, "other"), "unknownAgent");
  const forged = { "ono-principal": JSON.stringify({ account: "vera", role: "viewer" }) };
  const view = await cloud.fetch("/api/view", { token: tokenOf("other", "viewer"), headers: forged });
  assert.deepEqual((await view.json()).projects, []);
  assert.equal((await cloud.fetch("/api/view", { headers: forged })).status, 401);
  assert.equal((await cloud.fetch("/api/view", { token: mcp, headers: forged })).status, 403, "a role cannot be claimed");
  // A host of the same name in another account is another host.
  await cloud.socket("mac", tokenOf("other", "host", "mac"));
  assert.deepEqual(onod.closes, []);
  assert.equal((await cloud.view()).hosts.length, 1);
});

test("a host cannot speak for a session of another host", async t => {
  const cloud = await Worker.start(t);
  await cloud.host("mac");
  const { agent } = await cloud.tool("agents_create", { idempotencyKey: "create-one", harness: "codex", workspace: "file://mac/w" });
  const session = agent.id.slice("mac:".length);
  const key = { message: "m", session, attempt: "a" };
  const lies = [
    { type: "event", event: { id: "e", session, sequence: 1, event: { type: "ended", reason: "normal", stranded: false, evidence: null } } },
    { type: "reply", key, result: { type: "delivered" } },
    { type: "unresolved", key },
    { type: "cleared", key: { session, hold: "h" }, gateOpen: true },
    { type: "tab_holds", host: "mac", holds: [] },
  ];
  for (const lie of lies) {
    const linux = await cloud.host("linux");
    linux.say(lie);
    await eventually(() => linux.closes.includes(4403), `${lie.type} to be refused`);
  }
  assert.equal((await cloud.tool("agents_get", { agentId: agent.id })).agent.status, "starting");
});

test("a browser may call from ono-web's origin and no other", async t => {
  const cloud = await Worker.start(t);
  const from = (origin, init = {}) => cloud.fetch("/api/view", { ...init, headers: { origin } });
  assert.equal((await from("https://evil.test", { token: viewer })).status, 403);
  const preflight = await from(WEB, { method: "OPTIONS" });
  assert.equal(preflight.status, 204);
  assert.match(preflight.headers.get("access-control-allow-headers"), /authorization/);
  const answer = await from(WEB, { token: viewer });
  assert.equal(answer.status, 200);
  assert.equal(answer.headers.get("access-control-allow-origin"), WEB);
  // A refusal has to be readable too, or ono-web cannot tell it from a broken connection.
  assert.equal((await from(WEB)).headers.get("access-control-allow-origin"), WEB);
});

test("the access list is taken whole or not at all", () => {
  const good = { account: "vera", role: "mcp", sha256: "0".repeat(64) };
  assert.equal(parseAccess(JSON.stringify([good])).length, 1);
  for (const bad of [
    "", "{}", JSON.stringify([good, { ...good, role: "admin" }]), JSON.stringify([{ ...good, sha256: "abc" }]),
    JSON.stringify([{ ...good, role: "host" }]), JSON.stringify([{ ...good, role: "host", host: "a:b" }]),
    JSON.stringify([{ ...good, account: "" }]),
  ]) assert.throws(() => parseAccess(bad), undefined, bad);
});

test("a digest has to match in every byte", async () => {
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode("token")));
  const grants = bytes => parseAccess(JSON.stringify([{ account: "vera", role: "mcp", sha256: Buffer.from(bytes).toString("hex") }]));
  assert.ok(await authenticate(grants(digest), "Bearer token"));
  for (const at of digest.keys()) {
    const other = digest.with(at, digest[at] ^ 1);
    assert.equal(await authenticate(grants(other), "Bearer token"), null, `byte ${at}`);
  }
});

test("the token script makes a pair that works", async () => {
  const script = fileURLToPath(new URL("../scripts/token.mjs", import.meta.url));
  const token = execFileSync(process.execPath, [script, "vera", "host", "mac"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] }).trim();
  const sha256 = Buffer.from(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token))).toString("hex");
  const grants = parseAccess(JSON.stringify([
    { account: "vera", role: "host", host: "mac", sha256 }, { account: "vera", role: "mcp", sha256: "f".repeat(64) },
  ]));
  const expected = { account: "vera", role: "host", host: "mac" };
  const principal = await authenticate(grants, `Bearer ${token}`);
  assert.deepEqual(principal, expected);
  const inner = introduce(new Request("https://x.test", { headers: { authorization: `Bearer ${token}` } }), principal);
  assert.deepEqual([introduced(inner), inner.headers.get("authorization")], [expected, null]);
});
