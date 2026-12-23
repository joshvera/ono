// Getting in through Cloudflare Access, without a token.
import assert from "node:assert/strict";
import { test } from "node:test";
import { claims } from "../../ono-worker/test/support/cloudflare-access.mjs";
import { eventually, team, Worker } from "../../ono-worker/test/support/worker.mjs";
import { checkCredentials, defaultCredentials, loadCredentials, proofOf, storeCredentials } from "../src/settings.ts";
import { ENDPOINT, Page, PRODUCTION, VIEWER } from "./support/page.mjs";

const signedIn = more => Worker.signer.sign(claims(more));
const { web, endpoint } = PRODUCTION;
const signInLink = page => page.document.querySelector(`a[href="${endpoint}/api/signin"]`);

test("where Access is set up, whoever is signed in sees everything at once and can decide", async t => {
  const { worker: cloud, boss, crew: [worker] } = await team(t);
  const page = await Page.open(t, cloud, { web, token: null, jwt: signedIn() });
  await page.shows("Live");
  await page.shows("boss");
  assert.equal(page.document.querySelector("[name=token]"), null, "nobody asked for a token");
  assert.equal(page.dom.window.sessionStorage.length, 0);
  // This one goes to /mcp, where Access adds nothing and only the cookie speaks.
  boss.end("crashed");
  await page.press("Promote worker1");
  await page.shows("worker1 becomes the orchestrator of Ono");
  await page.press("Promote worker1");
  await page.hides("has no orchestrator");
  assert.equal((await cloud.view()).projects[0].orchestrator, worker.session);
});

test("when the session has ended, it says so and links to the sign-in, and does not go on trying", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { web, token: null });
  await page.shows("You are not signed in to Cloudflare Access, or your session has ended.");
  assert.equal(signInLink(page).textContent, "Sign in");
  assert.equal(page.document.querySelector("[name=endpoint]").value, endpoint);
  assert.equal(page.requests.length, 1);
});

test("a session that ends while the page is open takes away what was shown", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { web, token: null, jwt: signedIn() });
  await page.shows("boss");
  page.jwt = null;
  await cloud.restart();
  await page.shows("your session has ended");
  assert.ok(!page.text.includes("boss"));
  assert.ok(signInLink(page));
});

test("no network is not taken for an ended session, and a sign-in is offered in case it is the worker's alone", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { web, token: null, jwt: signedIn(), hasWorkerCookie: false });
  await page.shows("Cannot reach the worker.");
  await page.shows("Not connected");
  assert.equal(signInLink(page).textContent, "sign in again");
  page.hasWorkerCookie = true;
  await page.press("Try now");
  await page.shows("Live");
  assert.equal(signInLink(page), null);
});

test("someone without an account here is told so, and is not sent to sign in again", async t => {
  const cloud = await Worker.start(t);
  const page = await Page.open(t, cloud, { web, token: null, jwt: signedIn({ email: "stranger@example.com" }) });
  await page.shows("this worker has no account for your email address");
  assert.equal(signInLink(page), null);
});

test("elsewhere an empty token means the Access session, and coming back from signing in goes straight on", async t => {
  const { worker: cloud } = await team(t);
  const page = await Page.open(t, cloud, { token: null });
  await page.shows("Connect to your ono worker");
  assert.deepEqual(page.requests, []);
  page.type(page.document.querySelector("[name=endpoint]"), ENDPOINT);
  await page.press("Connect");
  await page.shows("You are not signed in to Cloudflare Access");
  assert.deepEqual(JSON.parse(page.dom.window.sessionStorage.getItem("ono-web.credentials")), { endpoint: ENDPOINT, token: null });
  // Still possible: a token.
  page.type(page.document.querySelector("[name=token]"), VIEWER);
  await page.press("Connect");
  await page.shows("Live");
  await page.press("Disconnect");
  await eventually(() => page.dom.window.sessionStorage.length === 0);
});

test("a token travels without cookies, and a session without a token", () => {
  assert.deepEqual(proofOf({ endpoint, token: "secret" }), { headers: { authorization: "Bearer secret" }, credentials: "omit" });
  assert.deepEqual(proofOf({ endpoint, token: null }), { headers: {}, credentials: "include" });
});

test("only a known place has a worker of its own, and both ways to get in survive a reload", () => {
  assert.deepEqual(defaultCredentials(web), { endpoint, token: null });
  for (const origin of ["https://ono.joshvera.dev.evil.test", "http://ono.joshvera.dev", "http://localhost:8000"]) {
    assert.equal(defaultCredentials(origin), null, origin);
  }
  const items = new Map();
  const storage = () => ({
    getItem: key => items.get(key) ?? null, setItem: (key, value) => items.set(key, value), removeItem: key => items.delete(key),
  });
  for (const token of [null, "secret"]) {
    storeCredentials(storage, { endpoint, token });
    assert.deepEqual(loadCredentials(storage), { endpoint, token });
  }
  items.set("ono-web.credentials", JSON.stringify({ endpoint }));
  assert.equal(loadCredentials(storage), null, "damaged");
  assert.deepEqual(checkCredentials(endpoint, "  ").value, { endpoint, token: null });
  assert.equal(checkCredentials(endpoint, "two words").field, "token");
});
