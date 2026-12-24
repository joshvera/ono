// Who may sign in to a local worker with a passkey, and whether an assertion (WebAuthn's proof of one sign-in) is good.
// ONO_PASSKEYS lists public keys, never a secret. Only the checks that need no memory are here. For the challenge see sessions.ts.
import { accountName } from "#worker/access";
import { flag, json, list, Malformed, object, oneOf, text } from "#worker/parse";
import type { Parse } from "#worker/parse";

export type Bytes = Uint8Array<ArrayBuffer>;

/** WebAuthn takes a name here, not an IP address. "localhost" is the one name that browsers trust without HTTPS. */
export const RP_ID = "localhost";

export type Passkey = {
  account: string;
  /** What the person calls the browser or device it is on. */
  name: string;
  /**
   * The page that made it, such as http://localhost:47800. A browser offers a passkey for localhost to a page on any port, also to
   * whatever an agent serves there. The port in the signed origin tells them apart, so it has to be listed and not taken from a request.
   */
  origin: string;
  id: string;
  alg: Algorithm;
  publicKey: CryptoKey;
};

type Algorithm = "ES256" | "RS256";

export const encode = (bytes: Uint8Array): string =>
  btoa(String.fromCharCode(...bytes)).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");

export const base64url: Parse<Bytes> = (value, at) => {
  const given = text(value, at);
  const wrong = () => new Malformed(`${at} must be base64url without padding`);
  if (!/^[\w-]+$/.test(given) || given.length % 4 === 1) throw wrong();
  const bytes = Uint8Array.from(atob(given.replaceAll("-", "+").replaceAll("_", "/")), char => char.charCodeAt(0));
  // Bits left over at the end would give one value two spellings.
  if (encode(bytes) !== given) throw wrong();
  return bytes;
};

const localOrigin: Parse<string> = (value, at) => {
  const given = text(value, at);
  // As a browser writes it: no port above 65535, and none at all for 80, which is therefore refused.
  const isCanonical = /^http:\/\/localhost:\d+$/.test(given) && URL.canParse(given) && new URL(given).origin === given;
  if (!isCanonical) throw new Malformed(`${at} must be like http://localhost:47800`);
  return given;
};

const IMPORT = {
  ES256: { name: "ECDSA", namedCurve: "P-256" },
  RS256: { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
} satisfies Record<Algorithm, EcKeyImportParams | RsaHashedImportParams>;

// publicKey is SubjectPublicKeyInfo, which is what a browser's getPublicKey() returns.
const entry = object({
  account: accountName, name: accountName, origin: localOrigin, id: base64url, alg: oneOf("ES256", "RS256"), publicKey: base64url,
});

/** Throws Malformed if any entry is wrong, its key included, so that a mistake never leaves half a list in force. */
export async function loadPasskeys(source: string): Promise<readonly Passkey[]> {
  const entries = list(entry)(json(source), "ONO_PASSKEYS");
  const passkeys = await Promise.all(entries.map(async ({ id, publicKey, ...rest }, index): Promise<Passkey> => {
    try {
      return { ...rest, id: encode(id), publicKey: await crypto.subtle.importKey("spki", publicKey, IMPORT[rest.alg], false, ["verify"]) };
    } catch {
      throw new Malformed(`ONO_PASSKEYS[${index}].publicKey must be a public key for ${rest.alg}`);
    }
  }));
  if (new Set(passkeys.map(({ id }) => id)).size !== passkeys.length) throw new Malformed("ONO_PASSKEYS must not repeat an id");
  return passkeys;
}

// ─── An assertion ────────────────────────────────────────────────────────────

export type Assertion = {
  id: string;
  /** What the browser says it asked for. The signature covers these exact bytes. */
  clientData: { bytes: Bytes; type: string; challenge: Bytes; origin: string; crossOrigin: boolean };
  authenticatorData: Bytes;
  signature: Bytes;
};

const clientData: Parse<Assertion["clientData"]> = (value, at) => {
  const bytes = base64url(value, at);
  let source: string;
  try {
    source = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    throw new Malformed(`${at} must be UTF-8`);
  }
  const optional: Parse<boolean> = (given, place) => given === undefined ? false : flag(given, place);
  return { bytes, ...object({ type: text, challenge: base64url, origin: text, crossOrigin: optional })(json(source), at) };
};

/** The JSON of a browser's PublicKeyCredential.toJSON() after a sign-in. */
export const assertion: Parse<Assertion> = (value, at) => {
  const { id, response } = object({
    id: base64url, response: object({ clientDataJSON: clientData, authenticatorData: base64url, signature: base64url }),
  })(value, at);
  return { id: encode(id), clientData: response.clientDataJSON, authenticatorData: response.authenticatorData, signature: response.signature };
};

/** Why an assertion proves nothing. For the log. */
export type Flaw = "type" | "origin" | "cross_origin" | "rp_id" | "user_not_present" | "user_not_verified" | "signature";

// The SHA-256 of the RP ID, one byte of flags and a counter of four bytes. Extensions may follow, and are not asked for.
const FLAGS_AT = 32;
const SHORTEST = 37;
const USER_PRESENT = 0x01;
const USER_VERIFIED = 0x04;

/**
 * Null if the passkey made this assertion, for its own page, with the person there and verified (Touch ID or a password).
 * That it answers our challenge, and for the first time, is for the caller to check. The counter is not checked: a passkey that is synced
 * between devices always says 0.
 */
export async function flawOf(passkey: Passkey, { clientData, authenticatorData, signature }: Assertion): Promise<Flaw | null> {
  if (clientData.type !== "webauthn.get") return "type";
  if (clientData.origin !== passkey.origin) return "origin";
  if (clientData.crossOrigin) return "cross_origin";
  const rpId = await sha256(new TextEncoder().encode(RP_ID));
  if (authenticatorData.length < SHORTEST || rpId.some((byte, index) => byte !== authenticatorData[index])) return "rp_id";
  const flags = authenticatorData[FLAGS_AT] ?? 0;
  if ((flags & USER_PRESENT) === 0) return "user_not_present";
  if ((flags & USER_VERIFIED) === 0) return "user_not_verified";
  const signed = new Uint8Array([...authenticatorData, ...await sha256(clientData.bytes)]);
  return await isSignedBy(passkey, signature, signed) ? null : "signature";
}

export const sha256 = async (bytes: Bytes): Promise<Bytes> => new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));

async function isSignedBy({ alg, publicKey }: Passkey, signature: Bytes, signed: Bytes): Promise<boolean> {
  switch (alg) {
    case "RS256": return crypto.subtle.verify("RSASSA-PKCS1-v1_5", publicKey, signature, signed);
    case "ES256": {
      const raw = rawEcdsa(signature);
      return raw !== null && crypto.subtle.verify({ name: "ECDSA", hash: "SHA-256" }, publicKey, raw, signed);
    }
  }
}

const P256_BYTES = 32;

/** WebAuthn signs with ASN.1: a sequence (0x30) of two integers (0x02), each with its length. Web Crypto wants both at full width. */
function rawEcdsa(der: Bytes): Bytes | null {
  if (der[0] !== 0x30 || der[1] !== der.length - 2) return null;
  const raw = new Uint8Array(2 * P256_BYTES);
  let at = 2;
  for (const end of [P256_BYTES, 2 * P256_BYTES]) {
    const length = der[at + 1] ?? 0;
    const integer = der.subarray(at + 2, at + 2 + length);
    if (der[at] !== 0x02 || length === 0 || integer.length !== length) return null;
    const [first = 0, second = 0] = integer;
    // A set top bit makes it negative. A zero in front is there only to prevent that.
    if (first >= 0x80 || (first === 0 && length > 1 && second < 0x80)) return null;
    const digits = first === 0 ? integer.subarray(1) : integer;
    if (digits.length > P256_BYTES) return null;
    raw.set(digits, end - digits.length);
    at += 2 + length;
  }
  return at === der.length ? raw : null;
}
