// Challenges and sessions over time. What the browser and the network add is in local.test.mjs.
import assert from "node:assert/strict";
import { test } from "node:test";
import { loadPasskeys } from "../src/passkeys.ts";
import { KEY_HEADER, Sessions } from "../src/sessions.ts";
import { Authenticator } from "./support/authenticator.mjs";

const ORIGIN = "http://localhost:47800";
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

async function setUp(...more) {
  const passkey = new Authenticator(ORIGIN);
  const clock = { now: 1_800_000_000_000 };
  const sessions = new Sessions(await loadPasskeys(JSON.stringify([passkey.entry, ...more.map(({ entry }) => entry)])), () => clock.now);
  const answer = async () => JSON.stringify(passkey.assert((await sessions.options(ORIGIN)).challenge));
  const signIn = async () => {
    const result = await sessions.signIn(ORIGIN, await answer());
    assert.equal(result.type, "signed_in");
    return result;
  };
  return { passkey, clock, sessions, answer, signIn };
}

const cookieOf = ({ cookie }) => cookie.split(";")[0];
const sent = (cookie, key) => new Headers({ ...(cookie === null ? {} : { cookie }), ...(key === null ? {} : { [KEY_HEADER]: key }) });
const refused = why => ({ type: "refused", why });

test("a challenge is good for one sign-in", async () => {
  const { sessions, answer } = await setUp();
  const once = await answer();
  assert.equal((await sessions.signIn(ORIGIN, once)).type, "signed_in");
  assert.deepEqual(await sessions.signIn(ORIGIN, once), refused("challenge"));
  const race = await answer();
  const results = await Promise.all(Array.from({ length: 8 }, () => sessions.signIn(ORIGIN, race)));
  assert.equal(results.filter(({ type }) => type === "signed_in").length, 1);
  assert.deepEqual(await sessions.signIn(ORIGIN, once), refused("challenge"), "also after others were used");
});

test("a challenge is good for five minutes", async () => {
  const { sessions, answer, clock } = await setUp();
  const [early, late] = [await answer(), await answer()];
  clock.now += 5 * MINUTE - 1;
  assert.equal((await sessions.signIn(ORIGIN, early)).type, "signed_in");
  clock.now += 1;
  assert.deepEqual(await sessions.signIn(ORIGIN, late), refused("challenge"));
  // Forgetting a used one must not make it good again.
  await sessions.signIn(ORIGIN, await answer());
  assert.deepEqual(await sessions.signIn(ORIGIN, early), refused("challenge"));
});

test("a challenge has to be from this process", async () => {
  const { passkey, sessions, signIn } = await setUp();
  const elsewhere = new Sessions(await loadPasskeys(JSON.stringify([passkey.entry])));
  const session = cookieOf(await signIn()).split("=")[1];
  for (const challenge of [
    (await elsewhere.options(ORIGIN)).challenge, Buffer.from("made up").toString("base64url"),
    // Made here, but for something else.
    Buffer.from(session).toString("base64url"),
  ]) assert.deepEqual(await sessions.signIn(ORIGIN, JSON.stringify(passkey.assert(challenge))), refused("challenge"));
});

test("a refused assertion does not use up its challenge", async () => {
  const { passkey, sessions } = await setUp();
  const { challenge } = await sessions.options(ORIGIN);
  const sign = options => sessions.signIn(ORIGIN, JSON.stringify(passkey.assert(challenge, options)));
  assert.deepEqual(await sign({ flags: 0x01 }), refused("user_not_verified"));
  assert.equal((await sign()).type, "signed_in");
});

test("a passkey signs in only where it was made", async () => {
  const elsewhere = new Authenticator("http://localhost:47801");
  const { passkey, sessions } = await setUp(elsewhere);
  const offered = async origin => (await sessions.options(origin)).allowCredentials.map(({ id }) => id);
  assert.deepEqual(await offered(ORIGIN), [passkey.entry.id]);
  assert.deepEqual(await offered("http://localhost:47801"), [elsewhere.entry.id]);
  assert.deepEqual(await offered("http://localhost:3000"), []);
  const { challenge } = await sessions.options(ORIGIN);
  assert.deepEqual(await sessions.signIn(ORIGIN, JSON.stringify(elsewhere.assert(challenge))), refused("unknown_passkey"));
  // An agent serves a page on port 3000, asks for the passkey there, and names that port in its own request.
  const relayed = JSON.stringify(passkey.assert(challenge, { client: { origin: "http://localhost:3000" } }));
  assert.deepEqual(await sessions.signIn("http://localhost:3000", relayed), refused("unknown_passkey"));
  assert.deepEqual(await sessions.signIn(ORIGIN, relayed), refused("origin"));
});

test("a session needs both halves, and they have to be of the same sign-in", async () => {
  const { sessions, signIn } = await setUp();
  const [one, two] = [await signIn(), await signIn()];
  const who = (cookie, key, origin = ORIGIN) => sessions.principalOf(origin, sent(cookie, key));
  assert.deepEqual(await who(cookieOf(one), one.key), { account: "vera", role: "viewer" });
  assert.equal(await who(cookieOf(one), null), null, "the cookie goes to every port");
  assert.equal(await who(null, one.key), null);
  assert.equal(await who(cookieOf(one), two.key), null);
  assert.equal(await who(cookieOf(one), ""), null);
  assert.equal(await who(cookieOf(one), one.key, "http://localhost:47801"), null, "another worker's session");
  assert.equal(await who(cookieOf(one), one.key, "http://127.0.0.1:47800"), null, "another origin with the same port");
  // Another port put one of the same name in front, on a longer path.
  assert.deepEqual(await who(`ono-session-47800=junk; theme=dark; ${cookieOf(one)}`, one.key), { account: "vera", role: "viewer" });
});

test("a changed session is no session", async () => {
  const { sessions, signIn } = await setUp();
  const signedIn = await signIn();
  const [name, value] = cookieOf(signedIn).split("=");
  const [body, mac] = value.split(".");
  const claims = JSON.parse(Buffer.from(body, "base64url"));
  const forged = Buffer.from(JSON.stringify({ ...claims, content: { ...claims.content, account: "other" } })).toString("base64url");
  for (const wrong of [`${forged}.${mac}`, body, `${body}.`, `${body}.${"A".repeat(43)}`, "", "a.b.c"]) {
    assert.equal(await sessions.principalOf(ORIGIN, sent(`${name}=${wrong}`, signedIn.key)), null, wrong);
  }
});

test("a session ends after twelve hours, or when the person signs out", async () => {
  const { sessions, signIn, clock } = await setUp();
  const [one, two] = [await signIn(), await signIn()];
  const isIn = async given => await sessions.principalOf(ORIGIN, sent(cookieOf(given), given.key)) !== null;
  assert.equal(one.expires, clock.now + 12 * HOUR);
  assert.equal(await sessions.signOut(ORIGIN, sent(cookieOf(one), null)), null, "another port cannot end it");
  assert.match(await sessions.signOut(ORIGIN, sent(cookieOf(one), one.key)), /^ono-session-47800=; .*Max-Age=0/);
  assert.deepEqual([await isIn(one), await isIn(two)], [false, true]);
  clock.now += 12 * HOUR - 1;
  assert.equal(await isIn(two), true);
  clock.now += 1;
  assert.equal(await isIn(two), false);
});

test("the cookie is out of reach for scripts and other sites", async () => {
  const { signIn } = await setUp();
  const { cookie } = await signIn();
  assert.match(cookie, /^ono-session-47800=[\w-]+\.[\w-]+; Path=\/; Max-Age=43200; HttpOnly; SameSite=Lax$/);
});
