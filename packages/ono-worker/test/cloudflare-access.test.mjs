// Who gets in through Cloudflare Access, as whom, and who does not.
import assert from "node:assert/strict";
import { createHmac } from "node:crypto";
import { test } from "node:test";
import { introduce } from "../src/access.ts";
import { assertionOf, parseCloudflareAccess, signIn, SigningKeys, Unavailable } from "../src/cloudflare-access.ts";
import { AUD, CF_ACCESS, claims, EMAIL, Signer, TEAM } from "./support/cloudflare-access.mjs";
import { tokenOf, WEB, Worker } from "./support/worker.mjs";

const NOW = 1_800_000_000_000;
const seconds = NOW / 1_000;
const at = (more = {}) => claims(more, NOW);
const signer = new Signer("key-1");
const access = parseCloudflareAccess(CF_ACCESS);

/** Signing keys with the network and the clock in the test's hands. */
function team() {
  const state = { listed: [signer.jwk], now: NOW, asked: 0, respond: () => Response.json({ keys: state.listed }) };
  const keys = new SigningKeys(TEAM, async url => {
    assert.equal(url, `https://${TEAM}/cdn-cgi/access/certs`);
    state.asked++;
    return state.respond();
  }, () => state.now);
  return { state, keys, check: jwt => signIn(access, keys, jwt, state.now) };
}

test("a valid JWT makes a viewer of the account that its email address belongs to, whatever its case", async () => {
  const { check } = team();
  for (const email of [EMAIL, "VERA@example.COM"]) {
    assert.deepEqual(await check(signer.sign(at({ email }))), { type: "viewer", principal: { account: "vera", role: "viewer" } });
  }
  const claiming = at({ email: "other@example.com", role: "host", host: "mac", account: "vera" });
  assert.deepEqual(await check(signer.sign(claiming)), { type: "viewer", principal: { account: "other", role: "viewer" } });
});

test("a JWT that is expired, early, or for something else proves nothing, and costs no request for keys", async () => {
  const { check, state } = team();
  const cases = {
    "expired": at({ exp: seconds - 1 }), "expiring now": at({ exp: seconds }), "not valid yet": at({ nbf: seconds + 1 }),
    "another application": at({ aud: ["b2".repeat(32)] }), "no application": at({ aud: [] }), "aud as text": at({ aud: AUD }),
    "another team": at({ iss: "https://evil.cloudflareaccess.com" }), "issuer without https": at({ iss: TEAM }),
    "issuer with more": at({ iss: `https://${TEAM}.evil.test` }), "exp as text": at({ exp: String(seconds + 60) }),
    "no exp": at({ exp: undefined }), "no nbf": at({ nbf: undefined }), "no aud": at({ aud: undefined }), "no iss": at({ iss: undefined }),
  };
  for (const [what, payload] of Object.entries(cases)) {
    assert.deepEqual(await check(signer.sign(payload)), { type: "unauthorized" }, what);
  }
  assert.equal(state.asked, 0);
});

test("only an RS256 signature by the team's own key counts", async () => {
  const { check } = team();
  const good = signer.sign(at());
  const [head, body, signature] = good.split(".");
  const part = value => Buffer.from(JSON.stringify(value)).toString("base64url");
  const hs256 = `${part({ alg: "HS256", kid: signer.kid })}.${body}`;
  const cases = {
    "someone else's key under the same ID": new Signer(signer.kid).sign(at()),
    "changed claims": `${head}.${part(at({ email: "other@example.com" }))}.${signature}`,
    "no signature": `${head}.${body}.`, "alg none": `${part({ alg: "none", kid: signer.kid })}.${body}.`,
    "alg none with a signature": `${part({ alg: "none", kid: signer.kid })}.${body}.${signature}`,
    "the public key as an HMAC secret": `${hs256}.${createHmac("sha256", signer.jwk.n).update(hs256).digest("base64url")}`,
    "another alg in the header": signer.sign(at(), { alg: "RS512" }), "no kid": signer.sign(at(), { kid: undefined }),
    "an extension nobody knows": signer.sign(at(), { crit: ["b64"] }),
    "a fourth part": `${good}.${signature}`, "nothing": "", "no JWT": "nonsense", "no JSON": `${head}.bm90IGpzb24.${signature}`,
  };
  for (const [what, jwt] of Object.entries(cases)) assert.deepEqual(await check(jwt), { type: "unauthorized" }, what);
  assert.equal((await check(good)).type, "viewer");
});

test("someone who is not listed is told apart from someone who is not signed in", async () => {
  const { check } = team();
  for (const email of ["stranger@example.com", "", undefined, null, [EMAIL], `${EMAIL} `, "__proto__", "constructor"]) {
    assert.deepEqual(await check(signer.sign(at({ email }))), { type: "forbidden" }, String(email));
  }
});

test("an address with a letter that only turns into another in lowercase is another person's", async () => {
  const { keys } = team();
  const kim = parseCloudflareAccess(JSON.stringify({ teamDomain: TEAM, aud: AUD, accounts: { "kim@example.com": "kim" } }));
  const verdict = async email => (await signIn(kim, keys, signer.sign(at({ email })), NOW)).type;
  const kelvin = String.fromCodePoint(0x212a);
  assert.equal(kelvin.toLowerCase(), "k");
  assert.deepEqual([await verdict("Kim@example.com"), await verdict(`${kelvin}im@example.com`)], ["viewer", "forbidden"]);
});

test("a new key is looked up as soon as something is signed with it, and the last one still counts", async () => {
  const { check, state } = team();
  const next = new Signer("key-2");
  await check(signer.sign(at()));
  await check(signer.sign(at()));
  assert.equal(state.asked, 1, "keys are kept");
  state.listed = [next.jwk, signer.jwk];
  assert.equal((await check(next.sign(at()))).type, "viewer");
  assert.equal((await check(signer.sign(at()))).type, "viewer");
  assert.equal(state.asked, 2);
});

test("invented key IDs cost one request a minute, and a key that is taken away stops counting within the hour", async () => {
  const { check, state } = team();
  const stranger = new Signer("stranger");
  const invented = n => stranger.sign(at(), { kid: `invented-${n}` });
  for (let n = 0; n < 4; n++) assert.equal((await check(invented(n))).type, "unauthorized");
  assert.equal(state.asked, 1);
  assert.equal((await check(signer.sign(at()))).type, "viewer", "the known key is not held up");
  state.now += 60_000;
  await check(invented(4));
  assert.equal(state.asked, 2);
  state.listed = [];
  state.now += 3_600_000;
  assert.equal((await check(signer.sign(claims({}, state.now)))).type, "unauthorized");
});

test("without the team's keys nobody is let in, and the next request tries again", async () => {
  const { check, state } = team();
  const works = state.respond;
  const failures = [
    () => { throw new TypeError("no network"); }, () => new Response("oops", { status: 500 }), () => new Response("<html>"),
    () => Response.json({}), () => Response.json({ keys: [{ kty: "RSA", kid: "key-1" }] }),
    () => new Response(null, { status: 302, headers: { location: "https://evil.test" } }),
  ];
  for (const respond of failures) {
    state.respond = respond;
    await assert.rejects(check(signer.sign(at())), Unavailable, String(respond));
  }
  // Keys of other kinds do not get in the way.
  state.listed = [{ kty: "EC", kid: "ec" }, signer.jwk];
  state.respond = works;
  assert.equal((await check(signer.sign(at()))).type, "viewer");
});

test("CF_ACCESS is taken whole or not at all, and its mistakes name no address", () => {
  const good = { teamDomain: TEAM, aud: AUD, accounts: { [EMAIL]: "vera" } };
  assert.deepEqual([...parseCloudflareAccess(JSON.stringify(good)).accounts], [[EMAIL, "vera"]]);
  const bad = [
    "", "[]", "{}", ...["teamDomain", "aud", "accounts"].map(name => ({ ...good, [name]: undefined })),
    { ...good, teamDomain: `https://${TEAM}` }, { ...good, teamDomain: "team" }, { ...good, teamDomain: "evil.test/.cloudflareaccess.com" },
    { ...good, aud: "" }, { ...good, aud: [AUD] }, { ...good, aud: "abc" }, { ...good, accounts: [EMAIL] },
    { ...good, accounts: { [EMAIL]: "" } }, { ...good, accounts: { [EMAIL]: "a:b" } }, { ...good, accounts: { [EMAIL]: { account: "vera" } } },
    { ...good, accounts: { vera: "vera" } }, { ...good, accounts: { "*@example.com ": "vera" } },
    { ...good, accounts: { [EMAIL]: "vera", "Vera@example.com": "other" } },
  ];
  for (const value of bad) {
    const secret = typeof value === "string" ? value : JSON.stringify(value);
    assert.throws(() => parseCloudflareAccess(secret), error => !/example/i.test(error.message), secret);
  }
});

test("the JWT comes from the header, or else from the cookie of that name, and goes no further", () => {
  const request = headers => new Request("https://x.test", { headers });
  const cookie = value => assertionOf(request({ cookie: value }));
  assert.equal(assertionOf(request({ "cf-access-jwt-assertion": "a.b.c", cookie: "CF_Authorization=d.e.f" })), "a.b.c");
  assert.equal(cookie("CF_Authorization=d.e.f"), "d.e.f");
  assert.equal(cookie("a=1; CF_Authorization=d.e.f; b=2"), "d.e.f");
  for (const other of ["", "a=1", "XCF_Authorization=d.e.f", "a=CF_Authorization=d.e.f", "CF_Authorization="]) assert.equal(cookie(other), null, other);
  const inner = introduce(request({ "cf-access-jwt-assertion": "a.b.c", cookie: "CF_Authorization=d.e.f" }), { account: "vera", role: "viewer" });
  assert.deepEqual([inner.headers.get("cookie"), inner.headers.get("cf-access-jwt-assertion")], [null, null]);
});

// ─── In workerd ──────────────────────────────────────────────────────────────

const byHeader = (more, by = Worker.signer) => ({ "cf-access-jwt-assertion": by.sign(claims(more)) });
const byCookie = (more, by = Worker.signer) => ({ cookie: `CF_Authorization=${by.sign(claims(more))}` });

test("someone signed in sees and decides as a viewer of their own account, and is nothing more", async t => {
  const cloud = await Worker.start(t);
  const { project } = await cloud.tool("projects_create", { name: "Secret" });
  for (const proof of [byHeader, byCookie]) {
    const projects = async more => (await (await cloud.fetch("/api/view", { headers: proof(more) })).json()).projects.map(({ id }) => id);
    assert.deepEqual(await projects(), [project.id]);
    assert.deepEqual(await projects({ email: "other@example.com" }), []);
    const status = async (path, init) => (await cloud.fetch(path, { headers: proof(), ...init })).status;
    assert.equal(await status("/api/clear", { method: "POST", body: JSON.stringify({ session: "s", hold: "h" }) }), 404, "it was looked up");
    assert.equal(await status("/mcp", { method: "POST", body: '{"jsonrpc":"2.0","id":1,"method":"ping"}' }), 200);
    assert.equal(await status("/api/hosts/mac/ws", { headers: { ...proof(), upgrade: "websocket" } }), 403, "never a host");
  }
  const stream = await cloud.fetch("/api/view/stream", { headers: byCookie() });
  assert.equal(stream.headers.get("content-type"), "text/event-stream");
  await stream.body.cancel();
  assert.equal(cloud.asked.length, 1, "the keys are fetched once");
});

test("a bad JWT is refused on every path, and a stranger is forbidden", async t => {
  const cloud = await Worker.start(t);
  const past = Math.floor(Date.now() / 1_000) - 10;
  const bad = [
    byHeader({ exp: past }), byHeader({ aud: ["b2".repeat(32)] }), byHeader({ iss: "https://evil.cloudflareaccess.com" }),
    byHeader({}, new Signer("key-1")), byCookie({ exp: past }), { "cf-access-jwt-assertion": "nonsense" },
    // The header is what Access vouches for, so a cookie does not make up for a bad one.
    { ...byHeader({ exp: past }), ...byCookie() },
  ];
  for (const headers of bad) {
    for (const path of ["/api/view", "/api/view/stream", "/mcp", "/api/hosts/mac/ws"]) assert.equal((await cloud.fetch(path, { headers })).status, 401);
  }
  const stranger = await cloud.fetch("/api/view", { headers: byHeader({ email: "stranger@example.com" }) });
  assert.deepEqual([stranger.status, (await stranger.json()).error.code], [403, "forbidden"]);
});

test("a rotated key works at once", async t => {
  const cloud = await Worker.start(t);
  const view = async by => (await cloud.fetch("/api/view", { headers: byHeader({}, by) })).status;
  assert.equal(await view(Worker.signer), 200);
  const next = new Signer("key-2");
  cloud.certs = [next.jwk, Worker.signer.jwk];
  assert.deepEqual([await view(next), await view(Worker.signer), cloud.asked.length], [200, 200, 2]);
});

test("a token decides alone, also for someone who is signed in", async t => {
  const cloud = await Worker.start(t);
  const status = async (path, token) => (await cloud.fetch(path, { token, headers: { ...byHeader(), ...byCookie() } })).status;
  assert.equal(await status("/api/view", tokenOf("vera", "viewer")), 200);
  assert.equal(await status("/api/view", tokenOf("vera", "mcp")), 403, "no more than the token allows");
  assert.equal(await status("/api/hosts/mac/ws", tokenOf("vera", "host", "mac")), 426, "a host is still a host");
  assert.equal(await status("/api/view", "wrong"), 401);
  assert.deepEqual(cloud.asked, []);
});

test("without CF_ACCESS, with a mistake in it, or without keys nobody signs in, and tokens still work", async t => {
  const listed = [Worker.signer.jwk];
  for (const [cfAccess, certs, status, code] of [
    [null, listed, 401, "unauthorized"], ["", listed, 500, "misconfigured"], ['{"teamDomain":"team"}', listed, 500, "misconfigured"],
    [CF_ACCESS, 500, 503, "access_unavailable"],
  ]) {
    const cloud = await Worker.start(t, { cfAccess });
    cloud.certs = certs;
    const refused = await cloud.fetch("/api/view", { headers: { ...byHeader(), origin: WEB } });
    assert.deepEqual([refused.status, (await refused.json()).error.code], [status, code]);
    assert.equal(refused.headers.get("access-control-allow-origin"), WEB, "ono-web can read why");
    assert.equal((await cloud.fetch("/api/view", { token: tokenOf("vera", "viewer") })).status, 200);
    assert.ok((await cloud.rpc("ping")).result);
    await cloud.host("mac");
  }
});

test("only ono-web may use the browser's session, and it may read the answers", async t => {
  const cloud = await Worker.start(t);
  const from = (origin, init) => cloud.fetch("/api/view", { ...init, headers: { ...byCookie(), origin } });
  for (const response of [await from(WEB), await from(WEB, { method: "OPTIONS" })]) {
    assert.ok(response.ok);
    assert.equal(response.headers.get("access-control-allow-credentials"), "true");
    assert.equal(response.headers.get("access-control-allow-origin"), WEB);
    assert.match(response.headers.get("vary"), /origin/);
    assert.match(response.headers.get("access-control-allow-headers"), /cf-access-jwt-assertion/);
  }
  for (const origin of ["https://evil.test", "https://sub.web.test", "null"]) {
    for (const method of ["GET", "POST", "OPTIONS"]) {
      const response = await from(origin, { method });
      assert.equal(response.status, 403, `${method} from ${origin}`);
      assert.equal(response.headers.get("access-control-allow-credentials"), null);
      assert.equal(response.headers.get("access-control-allow-origin"), null);
    }
  }
});

test("signing in leads back to ono-web, and nowhere else", async t => {
  const cloud = await Worker.start(t);
  const response = await cloud.fetch("/api/signin?to=https://evil.test", { redirect: "manual" });
  assert.deepEqual([response.status, response.headers.get("location")], [303, WEB]);
  assert.equal((await cloud.fetch("/api/signin", { method: "POST" })).status, 401);
});
