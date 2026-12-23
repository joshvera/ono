// The local worker as build:local makes it. The rules for assertions and sessions have their own tests.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { after, before, test } from "node:test";
import { Authenticator } from "./support/authenticator.mjs";
import { Local, TOKENS } from "./support/local.mjs";
import { eventually } from "./support/worker.mjs";

before(() => Local.build());
after(() => Local.clean());

/** A worker that lets this passkey in. The port is part of what is listed, so it has to be known first. */
async function withPasskey(t, options) {
  const local = await Local.start(t);
  const passkey = new Authenticator(local.origin, options);
  local.passkeys = JSON.stringify([passkey.entry]);
  await local.stop("SIGKILL");
  await local.boot();
  return { local, passkey };
}

const bearer = token => ({ authorization: `Bearer ${token}` });

for (const alg of ["ES256", "RS256"]) {
  test(`a person signs in with an ${alg} passkey and sees what agents and hosts did`, async t => {
    const { local, passkey } = await withPasskey(t, { alg });
    await local.connect();
    await local.tool("projects_create", { name: "Ono" });
    const answer = await local.signIn(passkey);
    assert.equal(answer.status, 200, answer.text);
    const [cookie] = answer.headers["set-cookie"];
    assert.match(cookie, new RegExp(`^ono-session-${local.port}=.*; HttpOnly; SameSite=Lax$`));
    const headers = { cookie: cookie.split(";")[0], "ono-session-key": answer.json().key };
    const view = await local.ask("/api/view", { headers });
    assert.equal(view.status, 200);
    assert.deepEqual(view.json().projects.map(({ name }) => name), ["Ono"]);
    assert.deepEqual(view.json().hosts.map(({ id, online }) => [id, online]), [["mac", true]]);
    // A viewer may decide, and may call the tools too. Only its own host may open the socket.
    const decide = await local.ask("/api/clear", { method: "POST", headers: { ...headers, origin: local.origin }, body: "{}" });
    assert.equal(decide.json().error.code, "invalid_request");
    const ping = await local.ask("/mcp", { method: "POST", headers, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "ping" }) });
    assert.equal(ping.status, 200);
    assert.equal((await local.ask("/api/hosts/mac/ws", { headers })).status, 403);
  });
}

test("neither half of a session works alone, and signing out ends both", async t => {
  const { local, passkey } = await withPasskey(t);
  const { cookie, ...key } = await local.person(passkey);
  const status = async headers => (await local.ask("/api/view", { headers })).status;
  assert.equal(await status({ cookie, ...key }), 200);
  assert.equal(await status({ cookie }), 401);
  assert.equal(await status(key), 401);
  assert.equal(await status({ cookie, ...key, ...bearer("wrong") }), 401, "a token decides alone");
  assert.equal(await status({ cookie, ...key, ...bearer(TOKENS.mcp) }), 403);
  const out = await local.ask("/api/signout", { method: "POST", headers: { cookie, ...key, origin: local.origin } });
  assert.equal(out.status, 204);
  assert.match(out.headers["set-cookie"][0], /Max-Age=0/);
  assert.equal(await status({ cookie, ...key }), 401);
});

test("an assertion is refused when repeated, for another page, or from a passkey that is not listed", async t => {
  const { local, passkey } = await withPasskey(t);
  const headers = { origin: local.origin };
  const { challenge } = (await local.ask("/api/signin/options", { method: "POST", headers })).json();
  const send = body => local.ask("/api/signin", { method: "POST", headers, body });
  const good = JSON.stringify(passkey.assert(challenge));
  const together = await Promise.all([send(good), send(good), send(good)]);
  assert.deepEqual(together.map(({ status }) => status).toSorted(), [200, 401, 401]);
  assert.equal((await send(good)).status, 401);
  assert.equal((await local.signIn(passkey, { client: { origin: "http://localhost:3000" } })).status, 401);
  assert.equal((await local.signIn(passkey, { rpId: "evil.test" })).status, 401);
  assert.equal((await local.signIn(new Authenticator(local.origin))).status, 401);
  // Whoever sends it may write any port into Host and Origin. The listed one counts.
  const forged = await local.ask("/api/signin", {
    method: "POST", host: "localhost:3000", headers: { origin: "http://localhost:3000" },
    body: JSON.stringify(passkey.assert(challenge, { client: { origin: "http://localhost:3000" } })),
  });
  assert.equal(forged.status, 401);
  await eventually(() => ["challenge", "origin", "rp_id", "unknown_passkey"].every(why => local.log.includes(`A sign-in was refused: ${why}`)));
  assert.equal((await send("{}")).status, 400);
  assert.equal((await send("x".repeat(20_000))).status, 413);
});

test("no header but a token or a session says who is calling", async t => {
  const { local } = await withPasskey(t);
  const forged = {
    "ono-principal": JSON.stringify({ account: "vera", role: "viewer" }), "tailscale-user-login": "vera@example.com",
    "cf-access-jwt-assertion": "a.b.c", "x-forwarded-user": "vera", "x-forwarded-for": "127.0.0.1", "mf-original-url": "http://localhost/api/view",
  };
  for (const path of ["/api/view", "/api/view/stream", "/mcp", "/api/hosts/mac/ws", "/api/signout"]) {
    assert.equal((await local.ask(path, { headers: forged })).status, 401, path);
  }
  assert.equal((await local.ask("/api/view", { headers: { ...forged, ...bearer(TOKENS.mcp) } })).status, 403, "a role cannot be claimed");
});

test("only this machine's names and only its own pages may ask", async t => {
  const { local, passkey } = await withPasskey(t);
  const headers = await local.person(passkey);
  for (const host of ["evil.test", `evil.test:${local.port}`, "localhost.evil.test", "192.168.1.2", "mac.tail1234.ts.net"]) {
    for (const path of ["/", "/api/view", "/mcp"]) assert.equal((await local.ask(path, { host, headers })).status, 421, `${host}${path}`);
  }
  for (const origin of ["https://evil.test", "http://localhost:3000", "null", `http://127.0.0.1:${local.port}`]) {
    assert.equal((await local.ask("/api/view", { headers: { ...headers, origin } })).status, 403, origin);
  }
  // Through a forward, the browser names the port of its own machine.
  const forwarded = await local.ask("/api/view", { host: "localhost:5000", headers: { origin: "http://localhost:5000", ...bearer(TOKENS.mcp) } });
  assert.equal(forwarded.status, 403);
  assert.equal(forwarded.json().error.code, "forbidden", "it got as far as the role");
});

test("ono-web is served from the same origin, at localhost only", async t => {
  const local = await Local.start(t);
  const index = await local.ask("/projects/anything");
  assert.equal(index.status, 200);
  assert.match(index.headers["content-type"], /^text\/html/);
  assert.match(index.headers["content-security-policy"], /connect-src 'self'; frame-ancestors 'none'/);
  const assets = [...index.text.matchAll(/(?:src|href)="(\/assets\/[^"]+)"/g)].map(([, path]) => path);
  assert.equal(assets.length, 2);
  for (const path of assets) {
    const { status, headers, text } = await local.ask(path);
    assert.equal(status, 200, path);
    assert.match(headers["content-type"], path.endsWith(".js") ? /^text\/javascript/ : /^text\/css/);
    assert.ok(text.length > 1_000);
  }
  for (const path of ["/assets/missing.js", "/assets/../version.json", "/assets/constructor"]) {
    const { status, text } = await local.ask(path);
    assert.ok(status === 404 || text === index.text, path);
  }
  assert.equal((await local.ask("/", { method: "POST" })).status, 405);
  const moved = await local.ask("/projects/x?y=1", { host: "127.0.0.1:5000" });
  assert.deepEqual([moved.status, moved.headers.location], [307, "http://localhost:5000/projects/x?y=1"]);
});

test("a list of passkeys with a mistake lets nobody sign in, and leaves the tokens alone", async t => {
  const local = await Local.start(t);
  await local.stop("SIGKILL");
  local.passkeys = "[{}]";
  await local.boot();
  const answer = await local.ask("/api/signin/options", { method: "POST" });
  assert.deepEqual([answer.status, answer.json().error.code], [500, "misconfigured"]);
  await eventually(() => local.log.includes("ONO_PASSKEYS is wrong"));
  await local.tool("projects_list");
});

test("kill -9 loses no stored state, and ends every session", async t => {
  const { local, passkey } = await withPasskey(t);
  const headers = await local.person(passkey);
  const onod = await local.connect();
  await local.tool("projects_create", { name: "Kept" });
  assert.deepEqual(await local.stop("SIGKILL"), { code: null, signal: "SIGKILL" });
  await local.boot();
  assert.deepEqual((await local.tool("projects_list")).projects.map(({ name }) => name), ["Kept"]);
  assert.equal((await local.ask("/api/view", { headers })).status, 401, "its secret was only in memory");
  const again = await local.person(passkey);
  await local.connect(onod);
  await eventually(async () => (await local.ask("/api/view", { headers: again })).json().hosts[0]?.online, "the host to be back");
});

/** An open view stream, which keeps a server from ending in good order. */
async function stream(local, headers) {
  const response = await fetch(`http://127.0.0.1:${local.port}/api/view/stream`, { headers });
  assert.equal(response.status, 200);
  const reader = response.body.getReader();
  // It breaks when the server ends.
  reader.closed.catch(() => {});
  assert.match(new TextDecoder().decode((await reader.read()).value), /event: view/);
  return reader;
}

test("SIGINT ends it at once, with connections open", async t => {
  const { local, passkey } = await withPasskey(t);
  await local.connect();
  const reader = await stream(local, await local.person(passkey));
  assert.notEqual(await local.stop("SIGINT", 5_000), null);
  await assert.rejects(reader.closed);
});

test("SIGTERM waits for open connections, so launchd has to follow it with SIGKILL", async t => {
  const local = await Local.start(t);
  await local.connect();
  await local.tool("projects_create", { name: "Kept" });
  // If this ever ends by itself, ExitTimeOut in the LaunchAgent is no longer needed.
  assert.equal(await local.stop("SIGTERM", 2_000), null);
  assert.deepEqual(await local.stop("SIGKILL"), { code: null, signal: "SIGKILL" });
  await local.boot();
  assert.deepEqual((await local.tool("projects_list")).projects.map(({ name }) => name), ["Kept"]);
});

test("it runs the Worker that Cloudflare runs, on the pinned workerd", async () => {
  const read = path => readFile(new URL(path, import.meta.url), "utf8");
  const date = /compatibility_?date"?\s*[:=]\s*"([\d-]+)"/i;
  assert.equal(date.exec(await read("../config.capnp"))[1], date.exec(await read("../wrangler.jsonc"))[1]);
  const { devDependencies } = JSON.parse(await read("../package.json"));
  assert.deepEqual(JSON.parse(await readFile(`${Local.directory}/version.json`, "utf8")), { workerd: devDependencies.workerd });
});
