// Signing in to a local worker with a passkey, and the session after it.
//
// A browser sends a cookie for localhost to every port, HttpOnly or not. Whatever an agent serves on another port gets it as soon as the
// person opens that page. So a session has two halves: the cookie, which no script can read, and a key, which the page keeps in its own
// storage (other ports cannot read that) and sends as a header. Neither is of use without the other.
//
// The secret behind both is made at the first request and exists only in this process. A restart ends every session, and so does
// a change to the list of passkeys, which needs a restart.
import { accountName } from "#worker/access";
import type { Principal } from "#worker/access";
import { assertion, base64url, encode, flawOf, RP_ID, sha256 } from "#worker/passkeys";
import type { Bytes, Flaw, Passkey } from "#worker/passkeys";
import { count, json, Malformed, object, record, text } from "#worker/parse";

export const KEY_HEADER = "ono-session-key";

const CHALLENGE_MS = 5 * 60_000;
const SESSION_MS = 12 * 3_600_000;

const utf8 = (source: string): Bytes => new TextEncoder().encode(source);
const random = (length: number): Bytes => crypto.getRandomValues(new Uint8Array(length));

// ─── Values that only this process can have made ─────────────────────────────

type Purpose = "challenge" | "session";
type Sealed = { nonce: string; expires: number; content: Record<string, unknown> };

const sealed = object({ nonce: text, expires: count, content: record });
const HMAC = { name: "HMAC", hash: "SHA-256" };

class Seals {
  readonly #secret = random(32);
  readonly #now: () => number;
  /** Used or ended ones by nonce, until they expire anyway. Only someone with a passkey can add to it. */
  readonly #spent = new Map<string, number>();

  constructor(now: () => number) {
    this.#now = now;
  }

  // Imported each time: workerd does not let one request wait for a promise of another.
  #key(use: "sign" | "verify"): Promise<CryptoKey> {
    return crypto.subtle.importKey("raw", this.#secret, HMAC, false, [use]);
  }

  async make(purpose: Purpose, lifetime: number, content: Record<string, unknown> = {}): Promise<{ value: string; expires: number }> {
    const expires = this.#now() + lifetime;
    const body = encode(utf8(JSON.stringify({ nonce: encode(random(16)), expires, content } satisfies Sealed)));
    const mac = await crypto.subtle.sign(HMAC, await this.#key("sign"), utf8(`${purpose}.${body}`));
    return { value: `${body}.${encode(new Uint8Array(mac))}`, expires };
  }

  /** Null if it was not made here for this purpose, or is too old. */
  async open(purpose: Purpose, value: string): Promise<Sealed | null> {
    const [, body = "", mac = ""] = /^([\w-]+)\.([\w-]{43})$/.exec(value) ?? [];
    if (body === "") return null;
    try {
      if (!await crypto.subtle.verify(HMAC, await this.#key("verify"), base64url(mac, "mac"), utf8(`${purpose}.${body}`))) return null;
      const content = sealed(json(new TextDecoder().decode(base64url(body, "body"))), purpose);
      return content.expires <= this.#now() ? null : content;
    } catch (error) {
      if (error instanceof Malformed) return null;
      throw error;
    }
  }

  isSpent({ nonce }: Sealed): boolean {
    return this.#spent.has(nonce);
  }

  /** False if it already was. There is no await in here, so two requests cannot both be first. */
  spend({ nonce, expires }: Sealed): boolean {
    const now = this.#now();
    for (const [old, until] of this.#spent) if (until <= now) this.#spent.delete(old);
    if (this.#spent.has(nonce)) return false;
    this.#spent.set(nonce, expires);
    return true;
  }
}

// ─── Signing in ──────────────────────────────────────────────────────────────

/** For PublicKeyCredential.parseRequestOptionsFromJSON() in the browser. */
export type SignInOptions = {
  challenge: string;
  rpId: string;
  timeout: number;
  userVerification: "required";
  /** The passkeys of the page that asks. When empty, none can sign in here yet, and the browser must not be asked for one. */
  allowCredentials: { type: "public-key"; id: string }[];
};

export type SignedIn = { type: "signed_in"; cookie: string; key: string; expires: number };
export type Refused = { type: "refused"; why: Flaw | "unknown_passkey" | "challenge" };

const session = object({ account: accountName, origin: text, key: text });

/** By port, since a cookie is shared between them. Two workers forwarded to one machine would otherwise end each other's sessions. */
const cookieName = (origin: string) => `ono-session-${new URL(origin).port}`;
const cookie = (origin: string, value: string, seconds: number) =>
  `${cookieName(origin)}=${value}; Path=/; Max-Age=${seconds}; HttpOnly; SameSite=Lax`;

export class Sessions {
  readonly #passkeys: readonly Passkey[];
  readonly #seals: Seals;

  constructor(passkeys: readonly Passkey[], now: () => number = Date.now) {
    this.#passkeys = passkeys;
    this.#seals = new Seals(now);
  }

  async options(origin: string): Promise<SignInOptions> {
    const { value } = await this.#seals.make("challenge", CHALLENGE_MS);
    const own = this.#passkeys.filter(passkey => passkey.origin === origin);
    return {
      challenge: encode(utf8(value)), rpId: RP_ID, timeout: 60_000, userVerification: "required",
      allowCredentials: own.map(({ id }) => ({ type: "public-key", id })),
    };
  }

  /** Throws Malformed if `body` is no assertion at all. */
  async signIn(origin: string, body: string): Promise<SignedIn | Refused> {
    const given = assertion(json(body), "assertion");
    const passkey = this.#passkeys.find(({ id, origin: own }) => id === given.id && own === origin);
    if (!passkey) return { type: "refused", why: "unknown_passkey" };
    const flaw = await flawOf(passkey, given);
    if (flaw !== null) return { type: "refused", why: flaw };
    // Last, so that nothing but a good assertion uses up a challenge.
    const challenge = await this.#seals.open("challenge", new TextDecoder().decode(given.clientData.challenge));
    if (challenge === null || !this.#seals.spend(challenge)) return { type: "refused", why: "challenge" };
    const key = encode(random(32));
    const { value, expires } = await this.#seals.make("session", SESSION_MS, {
      account: passkey.account, origin, key: encode(await sha256(utf8(key))),
    });
    return { type: "signed_in", cookie: cookie(origin, value, SESSION_MS / 1_000), key, expires };
  }

  async principalOf(origin: string, headers: Headers): Promise<Principal | null> {
    const found = await this.#find(origin, headers);
    return found && { account: found.account, role: "viewer" };
  }

  /** Ends the session here, not only in the browser. Returns the cookie that removes it there, or null if there was none. */
  async signOut(origin: string, headers: Headers): Promise<string | null> {
    const found = await this.#find(origin, headers);
    if (found === null) return null;
    this.#seals.spend(found.sealed);
    return cookie(origin, "", 0);
  }

  async #find(origin: string, headers: Headers): Promise<{ account: string; sealed: Sealed } | null> {
    const key = headers.get(KEY_HEADER);
    if (key === null) return null;
    const digest = encode(await sha256(utf8(key)));
    // Another port can add a cookie of the same name. It must not hide the real one.
    for (const pair of (headers.get("cookie") ?? "").split(";")) {
      const [name, value = ""] = pair.trim().split("=");
      const opened = name === cookieName(origin) ? await this.#seals.open("session", value) : null;
      if (opened === null) continue;
      const { account, origin: own, key: expected } = session(opened.content, "session");
      // The cookie's name only has the port, and 127.0.0.1 has the same ports as localhost.
      if (own === origin && digest === expected && !this.#seals.isSpent(opened)) return { account, sealed: opened };
    }
    return null;
  }
}
