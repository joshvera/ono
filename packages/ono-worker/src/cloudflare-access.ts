// People who signed in through Cloudflare Access. It proves an email address with a signed JWT, and the CF_ACCESS secret says
// whose account that is. This only ever makes a viewer: hosts and agents have tokens, see access.ts.
import { accountName } from "#worker/access";
import type { Principal } from "#worker/access";
import { count, json, list, Malformed, object, oneOf, record, text } from "#worker/parse";
import type { Parse } from "#worker/parse";

export type CloudflareAccess = {
  /** Such as team.cloudflareaccess.com. */
  teamDomain: string;
  /** The Application Audience tag of the Access application in front of this worker. */
  aud: string;
  /** From an email address in lowercase to an account. */
  accounts: ReadonlyMap<string, string>;
};

export type Verdict =
  | { type: "viewer"; principal: Principal }
  /** No valid proof. Signing in again can help. */
  | { type: "unauthorized" }
  /** Proven, but CF_ACCESS does not list this person. Signing in again is no use. */
  | { type: "forbidden" };

/** The team's signing keys could not be read, so nobody can be checked. */
export class Unavailable extends Error {}

const matching = (pattern: RegExp, expected: string): Parse<string> => (value, at) => {
  const given = text(value, at);
  if (!pattern.test(given)) throw new Malformed(`${at} must be ${expected}`);
  return given;
};

const printable = matching(/^[\x21-\x3f\x41-\x7e]+@[\x21-\x3f\x41-\x7e]+$/, "an email address in ASCII");
/** ASCII only, because toLowerCase makes ASCII letters of some others, and two people would become one. */
const email: Parse<string> = (value, at) => printable(value, at).toLowerCase();

const settings = object({
  teamDomain: matching(/^[a-z0-9-]+\.cloudflareaccess\.com$/, "like team.cloudflareaccess.com, without https://"),
  aud: matching(/^[0-9a-f]{64}$/, "the 64 hex digits of the application's AUD tag"),
  accounts: record,
});

/** Throws Malformed if anything is wrong, so that a typo never leaves half of it in force. */
export function parseCloudflareAccess(secret: string): CloudflareAccess {
  const { teamDomain, aud, accounts: given } = settings(json(secret), "CF_ACCESS");
  const accounts = new Map<string, string>();
  // By number, because the message goes to a log and an address is personal.
  for (const [index, [address, account]] of Object.entries(given).entries()) {
    const at = `CF_ACCESS.accounts entry ${index + 1}`;
    const key = email(address, at);
    if (accounts.has(key)) throw new Malformed(`${at} repeats an earlier address`);
    accounts.set(key, accountName(account, at));
  }
  return { teamDomain, aud, accounts };
}

/**
 * The JWT of a request. Access adds the header to what it lets through. On a path that it leaves public, such as /mcp,
 * there is only the browser's cookie. Both are the same JWT, and neither is trusted before signIn.
 */
export const assertionOf = ({ headers }: Request): string | null =>
  headers.get("cf-access-jwt-assertion") ?? /(?:^|;) *CF_Authorization=([^; ]+)/.exec(headers.get("cookie") ?? "")?.[1] ?? null;

// ─── Signing keys ────────────────────────────────────────────────────────────

/** Access signs with a new key every few weeks and lists it beside the last one. */
const KEEP_KEYS_MS = 3_600_000;
/** Anyone can invent key IDs. One that is not there makes the next ones wait this long before asking again. */
const AFTER_MISS_MS = 60_000;
const PATIENCE_MS = 5_000;
const RS256 = { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" };

const certs = object({ keys: list(record) });
const rsaKey = object({ kid: text, n: text, e: text });

export class SigningKeys {
  readonly #url: string;
  readonly #fetch: typeof fetch;
  readonly #now: () => number;
  #loaded: { keys: ReadonlyMap<string, CryptoKey>; at: number } | null = null;
  #missedAt = -Infinity;

  constructor(teamDomain: string, request: typeof fetch = (...args) => fetch(...args), now: () => number = Date.now) {
    this.#url = `https://${teamDomain}/cdn-cgi/access/certs`;
    this.#fetch = request;
    this.#now = now;
  }

  /** Looks again for an ID it does not know, since the keys may just have been rotated. */
  async find(kid: string): Promise<CryptoKey | null> {
    const now = this.#now();
    if (this.#loaded && now - this.#loaded.at < KEEP_KEYS_MS) {
      const known = this.#loaded.keys.get(kid);
      if (known) return known;
      if (now - this.#missedAt < AFTER_MISS_MS) return null;
    }
    // Not shared between requests: workerd does not let one wait for the network of another.
    const keys = await this.#load();
    this.#loaded = { keys, at: now };
    const found = keys.get(kid) ?? null;
    if (!found) this.#missedAt = now;
    return found;
  }

  async #load(): Promise<ReadonlyMap<string, CryptoKey>> {
    try {
      const response = await this.#fetch(this.#url, { redirect: "manual", signal: AbortSignal.timeout(PATIENCE_MS) });
      if (response.status !== 200) throw new Error(`it answered ${response.status}`);
      const listed = certs(await response.json(), "certs").keys.filter(({ kty }) => kty === "RSA");
      return new Map(await Promise.all(listed.map(async (entry, index): Promise<[string, CryptoKey]> => {
        const { kid, n, e } = rsaKey(entry, `certs.keys[${index}]`);
        return [kid, await crypto.subtle.importKey("jwk", { kty: "RSA", alg: "RS256", n, e }, RS256, false, ["verify"])];
      })));
    } catch (error) {
      throw new Unavailable(`${this.#url}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
}

// ─── The JWT ─────────────────────────────────────────────────────────────────

const bytesOf = (segment: string) =>
  Uint8Array.from(atob(segment.replaceAll("-", "+").replaceAll("_", "/")), char => char.charCodeAt(0));
const header = object({ alg: oneOf("RS256"), kid: text });
const claims = object({ iss: text, aud: list(text), exp: count, nbf: count });

/** Throws if it is no RS256 JWT with every claim that has to be checked. */
function unpack(token: string) {
  const [, head = "", body = "", signature = ""] = /^([\w-]+)\.([\w-]+)\.([\w-]+)$/.exec(token) ?? [];
  const read = (segment: string) => record(json(new TextDecoder("utf-8", { fatal: true }).decode(bytesOf(segment))), "JWT");
  const fields = read(head);
  // It would name extensions that must be understood. None are.
  if (fields.crit !== undefined) throw new Malformed("JWT.crit must be absent");
  const payload = read(body);
  return {
    kid: header(fields, "JWT").kid, claims: claims(payload, "JWT"),
    /** A service token has none. */
    email: payload.email,
    signed: new TextEncoder().encode(`${head}.${body}`), signature: bytesOf(signature),
  };
}

function tryUnpack(token: string): ReturnType<typeof unpack> | null {
  try {
    return unpack(token);
  } catch {
    // Whatever is wrong with it, it proves nothing.
    return null;
  }
}

/** Throws Unavailable if the keys cannot be read. */
export async function signIn(access: CloudflareAccess, keys: SigningKeys, token: string, now = Date.now()): Promise<Verdict> {
  const jwt = tryUnpack(token);
  if (!jwt) return { type: "unauthorized" };
  const { iss, aud, exp, nbf } = jwt.claims;
  const seconds = now / 1_000;
  // Before the signature, so that a JWT for something else costs no request for keys.
  if (iss !== `https://${access.teamDomain}` || !aud.includes(access.aud) || exp <= seconds || nbf > seconds) return { type: "unauthorized" };
  const key = await keys.find(jwt.kid);
  if (!key || !await crypto.subtle.verify(RS256, key, jwt.signature, jwt.signed)) return { type: "unauthorized" };
  const account = accountOf(access, jwt.email);
  return account === null ? { type: "forbidden" } : { type: "viewer", principal: { account, role: "viewer" } };
}

function accountOf({ accounts }: CloudflareAccess, proven: unknown): string | null {
  try {
    return accounts.get(email(proven, "JWT.email")) ?? null;
  } catch {
    return null;
  }
}
