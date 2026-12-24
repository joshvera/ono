// Whether one assertion is good, and which lists of passkeys are taken.
import assert from "node:assert/strict";
import { generateKeyPairSync } from "node:crypto";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { json, Malformed } from "../src/parse.ts";
import { assertion, flawOf, loadPasskeys } from "../src/passkeys.ts";
import { Authenticator, PRESENT, VERIFIED } from "./support/authenticator.mjs";

const ORIGIN = "http://localhost:47800";
const CHALLENGE = Buffer.from("a challenge").toString("base64url");
const load = entries => loadPasskeys(JSON.stringify(entries));
const flaw = async (entry, given) => flawOf((await load([entry]))[0], assertion(given, "assertion"));
const recorded = JSON.parse(readFileSync(new URL("./support/browser-assertions.json", import.meta.url), "utf8"));

for (const { browser, alg, id, publicKey, ...response } of recorded) {
  test(`what ${browser} signed with ${alg} on http://localhost is accepted`, async () => {
    const entry = { account: "vera", name: "laptop", origin: "http://localhost:18711", id, alg, publicKey };
    assert.equal(await flaw(entry, { id, response }), null);
    assert.equal(await flaw({ ...entry, origin: ORIGIN }, { id, response }), "origin");
  });
}

for (const alg of ["ES256", "RS256"]) {
  test(`${alg}: only the listed key, over exactly these bytes`, async () => {
    const passkey = new Authenticator(ORIGIN, { alg });
    const good = passkey.assert(CHALLENGE);
    assert.equal(await flaw(passkey.entry, good), null);
    const stranger = new Authenticator(ORIGIN, { alg });
    assert.equal(await flaw(passkey.entry, stranger.assert(CHALLENGE)), "signature");
    const other = passkey.assert(Buffer.from("another challenge").toString("base64url"));
    const mixed = { ...good, response: { ...good.response, clientDataJSON: other.response.clientDataJSON } };
    assert.equal(await flaw(passkey.entry, mixed), "signature", "client data of another sign-in");
    const data = Buffer.from(good.response.authenticatorData, "base64url");
    data[36] ^= 1;
    const counted = { ...good, response: { ...good.response, authenticatorData: data.toString("base64url") } };
    assert.equal(await flaw(passkey.entry, counted), "signature", "a changed counter");
  });
}

test("a good signature is not enough", async () => {
  const passkey = new Authenticator(ORIGIN);
  const signed = options => flaw(passkey.entry, passkey.assert(CHALLENGE, options));
  assert.equal(await signed({ client: { type: "webauthn.create" } }), "type");
  for (const origin of ["http://localhost:3000", "http://localhost", "https://localhost:47800", "http://127.0.0.1:47800", `${ORIGIN}.evil.test`]) {
    assert.equal(await signed({ client: { origin } }), "origin", origin);
  }
  assert.equal(await signed({ client: { crossOrigin: true } }), "cross_origin");
  assert.equal(await signed({ client: { crossOrigin: undefined } }), null, "older browsers leave it out");
  assert.equal(await signed({ rpId: "127.0.0.1" }), "rp_id");
  assert.equal(await signed({ flags: VERIFIED }), "user_not_present");
  assert.equal(await signed({ flags: PRESENT }), "user_not_verified");
});

test("an ECDSA signature has one spelling", async () => {
  const passkey = new Authenticator(ORIGIN);
  const spelled = async change => {
    const good = passkey.assert(CHALLENGE);
    const signature = change(Buffer.from(good.response.signature, "base64url")).toString("base64url");
    return flaw(passkey.entry, { ...good, response: { ...good.response, signature } });
  };
  // r and s are shorter in some signatures. All of them have to be read.
  for (let n = 0; n < 600; n++) assert.equal(await spelled(der => der), null);
  // The same two numbers, written in a way that ASN.1 does not allow. The first is written with a zero in front if its top bit is set.
  const respelled = { "a needless zero": [false, 1], "a zero left out": [true, -1] };
  for (const [what, [hasZero, more]] of Object.entries(respelled)) {
    let isRespelled = false;
    // Half of all signatures will do.
    while (!isRespelled) {
      const flaw = await spelled(der => {
        isRespelled = (der[4] === 0) === hasZero;
        if (!isRespelled) return der;
        const rest = hasZero ? der.subarray(5) : Buffer.concat([Buffer.from([0]), der.subarray(4)]);
        return Buffer.concat([Buffer.from([0x30, der[1] + more, 0x02, der[3] + more]), rest]);
      });
      assert.equal(flaw, isRespelled ? "signature" : null, what);
    }
  }
  const wrong = {
    "cut short": der => der.subarray(0, -1),
    "something after it": der => Buffer.concat([der, Buffer.from([0])]),
    "something after the integers": der => Buffer.concat([Buffer.from([0x30, der[1] + 1]), der.subarray(2), Buffer.from([0])]),
    "no sequence": der => Buffer.concat([Buffer.from([0x31]), der.subarray(1)]),
    "an integer longer than the rest": der => Buffer.concat([der.subarray(0, 3), Buffer.from([0x7f]), der.subarray(4)]),
    "a negative integer": () => Buffer.from([0x30, 6, 2, 1, 0x80, 2, 1, 1]),
    "zeros": () => Buffer.from([0x30, 6, 2, 1, 0, 2, 1, 0]),
    "nearly nothing": () => Buffer.from([0x30]),
  };
  for (const [what, change] of Object.entries(wrong)) assert.equal(await spelled(change), "signature", what);
});

test("what is no assertion is refused before anything is computed", () => {
  const passkey = new Authenticator(ORIGIN);
  const good = passkey.assert(CHALLENGE);
  const changed = response => ({ ...good, response: { ...good.response, ...response } });
  const bytes = value => Buffer.from(value).toString("base64url");
  for (const bad of [
    null, [], {}, { ...good, id: "" }, { ...good, id: "a+b/" }, { ...good, id: "AB" }, { ...good, response: null }, changed({ signature: 7 }),
    changed({ clientDataJSON: bytes("no JSON") }), changed({ clientDataJSON: bytes("{}") }), changed({ clientDataJSON: bytes([0xff, 0xfe]) }),
  ]) assert.throws(() => assertion(bad, "assertion"), Malformed, JSON.stringify(bad));
  assert.throws(() => assertion(json("nonsense"), "assertion"), Malformed);
});

test("the list of passkeys is taken whole or not at all", async () => {
  const { entry } = new Authenticator(ORIGIN);
  const { entry: second } = new Authenticator("http://localhost:47801", { alg: "RS256" });
  assert.equal((await load([entry, second])).length, 2);
  assert.deepEqual(await load([]), []);
  for (const wrong of [{ id: "" }, { id: "not base64url!" }, { alg: "none" }, { alg: "HS256" }, { publicKey: undefined }, { account: "" }, { name: "a b" }]) {
    await assert.rejects(load([second, { ...entry, ...wrong }]), Malformed, JSON.stringify(wrong));
  }
  await assert.rejects(load([entry, { ...second, id: entry.id }]), Malformed, "one id twice");
  for (const wrong of ["", "{}", "null"]) await assert.rejects(loadPasskeys(wrong), Malformed);
});

test("an origin is one that a browser can have", async () => {
  const { entry } = new Authenticator(ORIGIN);
  const at = origin => load([{ ...entry, origin }]);
  for (const port of [1, 79, 81, 65_535]) assert.equal((await at(`http://localhost:${port}`)).length, 1, String(port));
  for (const origin of [
    "http://localhost:0800", "http://localhost:80", "http://localhost:65536", "http://localhost:99999", "http://localhost:*", "http://localhost:",
    "http://localhost", "http://localhost:47800/", "https://localhost:47800", "http://127.0.0.1:47800", "http://[::1]:47800",
  ]) await assert.rejects(at(origin), Malformed, origin);
});

test("a key that is none, or of another kind, is a mistake in the list", async () => {
  const [es256, rs256] = ["ES256", "RS256"].map(alg => new Authenticator(ORIGIN, { alg }).entry);
  const p384 = generateKeyPairSync("ec", { namedCurve: "P-384" }).publicKey.export({ format: "der", type: "spki" }).toString("base64url");
  for (const [what, wrong] of Object.entries({
    "an RSA key as ES256": { ...rs256, alg: "ES256" }, "a P-256 key as RS256": { ...es256, alg: "RS256" }, "a P-384 key": { ...es256, publicKey: p384 },
    "a key cut short": { ...es256, publicKey: es256.publicKey.slice(0, 80) }, "no key at all": { ...es256, publicKey: "AAAA" },
  })) await assert.rejects(load([new Authenticator(ORIGIN).entry, wrong]), { constructor: Malformed, message: /^ONO_PASSKEYS\[1\]\.publicKey/ }, what);
});
