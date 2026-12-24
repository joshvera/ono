// Getting in at a local worker with a passkey: the real bundle, the real workerd, and a browser in software.
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { Authenticator } from "../../ono-worker/test/support/authenticator.mjs";
import { Local } from "../../ono-worker/test/support/local.mjs";
import { eventually } from "../../ono-worker/test/support/worker.mjs";
import { Browser, LocalPage, localFiles } from "./support/local-page.mjs";
import { script as production } from "./support/page.mjs";

before(() => Local.build());
after(() => Local.clean());

const SIGN_IN = "Sign in with your passkey";
const SESSION = "ono-web.session";

/** What `ono local allow` does with the line that the page shows. */
async function allow(local, line) {
  const [, name, port, alg, id, publicKey] = /^ono local allow (\S+) (\d+):(ES256|RS256):([\w-]+):([\w-]+)$/.exec(line);
  const listed = JSON.parse(local.passkeys);
  local.passkeys = JSON.stringify([...listed, { account: "vera", name, origin: `http://localhost:${port}`, id, alg, publicKey }]);
  await restart(local);
}
async function restart(local) {
  await local.stop("SIGKILL");
  await local.boot();
}

/** A worker with a project, and a browser whose passkey is allowed there. */
async function setUp(t) {
  const local = await Local.start(t);
  const browser = new Browser();
  const passkey = new Authenticator(local.origin);
  browser.passkeys.push(passkey);
  local.passkeys = JSON.stringify([passkey.entry]);
  await restart(local);
  await local.tool("projects_create", { name: "Kept" });
  const open = () => LocalPage.open(t, local, browser);
  const signIn = async () => {
    const page = await open();
    await page.press(SIGN_IN);
    await page.shows("Live");
    return page;
  };
  return { local, browser, passkey, open, signIn };
}
const line = page => page.document.querySelector(".command").textContent;
const keyOf = page => page.dom.window.localStorage.getItem(SESSION);

test("a new browser makes a passkey, waits until the line it shows was run, and signs in", async t => {
  const local = await Local.start(t);
  await local.tool("projects_create", { name: "Kept" });
  const browser = new Browser();
  const first = await LocalPage.open(t, local, browser);
  await first.shows("This browser needs a passkey");
  first.type(first.document.querySelector("[name=name]"), "-x; rm");
  await first.press("Make a passkey");
  await first.shows("start with a letter or a digit");
  assert.equal(browser.dialogs.length, 0, "a name that is no name goes into no command");
  first.type(first.document.querySelector("[name=name]"), "my-laptop");
  await first.press("Make a passkey");
  await first.shows("Now allow this passkey");
  const [made] = browser.dialogs;
  assert.deepEqual([made.rp.id, made.user.name, made.authenticatorSelection.userVerification], ["localhost", "ono (my-laptop)", "required"]);
  const command = line(first);
  assert.match(command, new RegExp(`^ono local allow my-laptop ${local.port}:ES256:`));
  await first.press("Copy");
  await first.shows("Copied");
  assert.equal(first.copied, command);
  // The public key can be read only once, so a reload must not lose it.
  first.close();
  const page = await LocalPage.open(t, local, browser);
  await page.shows("Now allow this passkey");
  assert.equal(line(page), command);
  await allow(local, command);
  await page.shows("This browser is allowed now.");
  await page.press(SIGN_IN);
  await page.shows("Live");
  await page.shows("Kept");
  assert.equal(browser.dialogs.length, 2);
  assert.deepEqual(Object.keys({ ...page.dom.window.localStorage }), [SESSION], "nothing waits any more");
  assert.deepEqual(page.logged, []);
});

test("the key goes in a header beside the cookie, to this worker alone, and survives a reload", async t => {
  const { browser, open, signIn } = await setUp(t);
  const first = await signIn();
  const { key } = JSON.parse(keyOf(first));
  const { headers, credentials } = first.requests.find(({ path }) => path === "/api/view/stream");
  assert.deepEqual([{ ...headers }, credentials], [{ "ono-session-key": key }, "same-origin"]);
  assert.ok(!first.dom.window.document.cookie, "no script can read the other half");
  first.close();
  const page = await open();
  await page.shows("Live");
  assert.equal(browser.dialogs.length, 1, "nobody had to sign in again");
  assert.ok(!page.text.includes("Cloudflare"));
});

test("a person decides with the session", async t => {
  const { local, signIn } = await setUp(t);
  const onod = await local.connect();
  const { projects: [project] } = await local.tool("projects_list");
  const { agent } = await local.tool("agents_create", {
    idempotencyKey: "create-one", harness: "claude-code", workspace: "file://mac/w", name: "worker1", projectId: project.id,
  });
  const page = await signIn();
  onod.tab(agent.id.slice("mac:".length)).ready();
  await page.press("Promote worker1");
  await page.shows("worker1 becomes the orchestrator of Kept");
  await page.press("Promote worker1");
  await page.hides("has no orchestrator");
  assert.equal(page.requests.at(-1).path, "/mcp");
});

test("signing out ends the session at the worker too, and in the other tabs", async t => {
  const { browser, local, open, signIn } = await setUp(t);
  const page = await signIn();
  const cookie = [...browser.cookies].map(pair => pair.join("=")).join("; ");
  const { key } = JSON.parse(keyOf(page));
  browser.stored = { [SESSION]: keyOf(page) };
  const other = await open();
  await other.shows("Live");
  await page.press("Sign out");
  await page.shows("Sign in to ono");
  assert.ok(!page.text.includes("Kept"));
  assert.ok(!page.text.includes("has ended"), "the person knows");
  assert.equal(keyOf(page), null);
  await eventually(() => browser.cookies.size === 0);
  assert.equal((await local.ask("/api/view", { headers: { cookie, "ono-session-key": key } })).status, 401);
  other.hears(SESSION, null);
  await other.shows("Sign in to ono");
});

test("signing in on another tab replaces the session here, instead of ending it", async t => {
  const { signIn } = await setUp(t);
  const page = await signIn();
  const old = keyOf(page);
  const other = await signIn();
  assert.notEqual(keyOf(other), old);
  page.hears(SESSION, keyOf(other));
  await eventually(() => page.requests.at(-1).headers["ono-session-key"] === JSON.parse(keyOf(other)).key);
  await page.shows("Live");
});

test("when the worker restarts, what was shown goes away and one tap brings it back", async t => {
  const { local, signIn } = await setUp(t);
  const page = await signIn();
  await page.shows("Kept");
  await restart(local);
  await page.shows("Your session has ended. Sign in again.");
  assert.ok(!page.text.includes("Kept"));
  assert.equal(keyOf(page), null);
  await page.press(SIGN_IN);
  await page.shows("Live");
  await page.shows("Kept");
});

test("signing out after an ended session does not say that it ended", async t => {
  const { local, signIn } = await setUp(t);
  const page = await signIn();
  await restart(local);
  await page.shows("Your session has ended.");
  await page.press(SIGN_IN);
  await page.shows("Live");
  // The person signs out on another tab.
  page.hears(SESSION, null);
  await page.shows("Sign in to ono");
  assert.ok(!page.text.includes("has ended"));
});

test("a session that ended under an open stream is noticed at the next decision", async t => {
  const { browser, local, signIn } = await setUp(t);
  const onod = await local.connect();
  const { projects: [project] } = await local.tool("projects_list");
  const { agent } = await local.tool("agents_create", {
    idempotencyKey: "create-one", harness: "claude-code", workspace: "file://mac/w", name: "worker1", projectId: project.id,
  });
  const page = await signIn();
  onod.tab(agent.id.slice("mac:".length)).ready();
  await page.press("Promote worker1");
  await page.shows("worker1 becomes the orchestrator of Kept");
  browser.cookies.clear();
  await page.press("Promote worker1");
  await page.shows("Your session has ended. Sign in again.");
  assert.equal((await local.tool("projects_list")).projects[0].orchestrator, "vacant");
});

test("a passkey that is no longer allowed cannot come back, and a new one can be made", async t => {
  const { local, signIn } = await setUp(t);
  const page = await signIn();
  local.passkeys = "[]";
  await restart(local);
  await page.shows("Your session has ended.");
  await page.shows("This browser needs a passkey");
  assert.equal(page.find(SIGN_IN), null);
});

test("another browser than the allowed one is told so, and can be set up as well", async t => {
  const { local, passkey } = await setUp(t);
  const browser = new Browser();
  const page = await LocalPage.open(t, local, browser);
  await page.press(SIGN_IN);
  await page.shows("this browser has no passkey for this page");
  await page.press("Set up this browser");
  await page.press("Make a passkey");
  await page.shows("Now allow this passkey");
  await allow(local, line(page));
  await page.shows("This browser is allowed now.");
  await page.press(SIGN_IN);
  await page.shows("Live");
  // A second one on the same device would only be confusing.
  const used = new Browser();
  used.passkeys.push(passkey);
  const again = await LocalPage.open(t, local, used);
  await again.press("Set up this browser");
  await again.press("Make a passkey");
  await again.shows("This device already has a passkey that is allowed here.");
  assert.equal(used.passkeys.length, 1);
  await again.press(SIGN_IN);
  await again.shows("Live");
});

test("a cancelled dialog changes nothing", async t => {
  const { browser, open } = await setUp(t);
  browser.cancels = true;
  const page = await open();
  await page.press(SIGN_IN);
  await page.shows("Either you cancelled");
  browser.cancels = false;
  await page.press(SIGN_IN);
  await page.shows("Live");
});

test("a browser without passkeys says so, and the button still works", async t => {
  const { open } = await setUp(t);
  const page = await open();
  delete page.dom.window.PublicKeyCredential;
  await page.press(SIGN_IN);
  await page.shows("This browser cannot use passkeys.");
  await page.press(SIGN_IN);
  await page.shows("This browser cannot use passkeys.");
  assert.equal(page.find(SIGN_IN).disabled, false);
});

test("a mistake in the list is shown also while a passkey waits, which goes on once it is mended", async t => {
  const local = await Local.start(t);
  const page = await LocalPage.open(t, local, new Browser());
  await page.press("Make a passkey");
  await page.shows("Now allow this passkey");
  const command = line(page);
  local.passkeys = JSON.stringify([{ ...new Authenticator(local.origin).entry, publicKey: "AAAA" }]);
  await restart(local);
  await page.shows("the worker’s list of passkeys has a mistake");
  local.passkeys = "[]";
  await restart(local);
  await page.shows("Now allow this passkey");
  assert.equal(line(page), command);
  await allow(local, command);
  await page.shows("This browser is allowed now.");
});

test("a worker that cannot be reached, or has a mistake in its list, is no reason to make a passkey", async t => {
  const { local, passkey, open } = await setUp(t);
  await local.stop("SIGKILL");
  const page = await open();
  await page.shows("Cannot reach the worker.");
  assert.equal(page.find("Make a passkey"), null);
  local.passkeys = JSON.stringify([{ ...passkey.entry, publicKey: "AAAA" }]);
  await local.boot();
  await page.shows("the worker’s list of passkeys has a mistake");
  assert.equal(page.find("Make a passkey"), null);
  local.passkeys = JSON.stringify([passkey.entry]);
  await restart(local);
  await page.press(SIGN_IN);
  await page.shows("Live");
});

test("each place gets its own way in", async () => {
  const { script: local } = await localFiles();
  assert.ok(local.includes("ono local allow") && !local.includes("Worker address"));
  assert.ok(production.includes("Worker address") && !production.includes("ono local allow") && !production.includes("/api/signin/options"));
});
