// Signing in at a local worker with a passkey, and making one. The worker's side is in ono-worker's passkeys.ts and sessions.ts.
import { fields, list, number, text } from "#web/parse";
import type { LocalSession } from "#web/settings";

/** Not the storage itself: a browser that blocks it throws as soon as anyone asks for it. */
type Open = () => Storage;

const PATIENCE_MS = 10_000;

const encode = (bytes: ArrayBuffer): string =>
  btoa(String.fromCharCode(...new Uint8Array(bytes))).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
const decode = (source: string): Uint8Array<ArrayBuffer> =>
  Uint8Array.from(atob(source.replaceAll("-", "+").replaceAll("_", "/")), char => char.charCodeAt(0));

const post = (path: string, init: RequestInit = {}): Promise<Response> => fetch(location.origin + path, {
  method: "POST", signal: AbortSignal.timeout(PATIENCE_MS), cache: "no-store", credentials: "same-origin", redirect: "error",
  referrerPolicy: "no-referrer", ...init,
});

// ─── What the worker offers ──────────────────────────────────────────────────

export type Offer =
  /** The IDs of the passkeys that may sign in on this page. None at first. */
  | { type: "ready"; ids: string[]; options: PublicKeyCredentialRequestOptions }
  /** Its list of passkeys has a mistake, so nobody can sign in. */
  | { type: "misconfigured" }
  | { type: "unreachable" };

export async function ask(): Promise<Offer> {
  try {
    const response = await post("/api/signin/options");
    if (response.status === 500) return { type: "misconfigured" };
    if (!response.ok) return { type: "unreachable" };
    const get = fields(await response.json(), "options");
    const ids = get("allowCredentials", list((value, at) => fields(value, at)("id", text)));
    return { type: "ready", ids, options: {
      challenge: decode(get("challenge", text)), rpId: get("rpId", text), timeout: get("timeout", number), userVerification: "required",
      allowCredentials: ids.map(id => ({ type: "public-key", id: decode(id) })),
    } };
  } catch {
    // No network, or something else answers on this port.
    return { type: "unreachable" };
  }
}

// ─── Signing in and out ──────────────────────────────────────────────────────

export type SignIn =
  | { type: "signed_in"; session: LocalSession }
  /** The person said no or took too long, or this browser has none of the passkeys. The browser does not tell which. */
  | { type: "declined" }
  | { type: "refused" }
  /** It has no passkeys at all, as in some apps that show pages. */
  | { type: "unsupported" }
  /** Look at the offer again: it says what is wrong. */
  | { type: "no_offer" };

/** Shows the browser's own dialog, so only after a click. */
export async function signIn(): Promise<SignIn> {
  const offer = await ask();
  // Without IDs the browser would offer the passkeys of every other page on localhost.
  if (offer.type !== "ready" || offer.ids.length === 0) return { type: "no_offer" };
  if (!("PublicKeyCredential" in window) || !("credentials" in navigator)) return { type: "unsupported" };
  const credential = await navigator.credentials.get({ publicKey: offer.options }).catch(() => null);
  if (!(credential instanceof PublicKeyCredential) || !(credential.response instanceof AuthenticatorAssertionResponse)) return { type: "declined" };
  const { clientDataJSON, authenticatorData, signature } = credential.response;
  try {
    // Not toJSON(), which older browsers and some password managers lack.
    const response = await post("/api/signin", { headers: { "content-type": "application/json" }, body: JSON.stringify({
      id: credential.id,
      response: { clientDataJSON: encode(clientDataJSON), authenticatorData: encode(authenticatorData), signature: encode(signature) },
    }) });
    if (response.status === 401) return { type: "refused" };
    if (!response.ok) return { type: "no_offer" };
    return { type: "signed_in", session: { endpoint: location.origin, key: fields(await response.json(), "session")("key", text) } };
  } catch {
    return { type: "no_offer" };
  }
}

/** Ends the session at the worker too. If that fails, it is over there after some hours, and here at once. */
export async function signOut({ key }: LocalSession): Promise<void> {
  // Also when the page is closed right after.
  await post("/api/signout", { headers: { "ono-session-key": key }, keepalive: true }).catch(() => {});
}

// ─── Making a passkey ────────────────────────────────────────────────────────

/** A new passkey that waits for the person to allow it. Its public key can be read only once, when it is made. */
export type Pending = { id: string; command: string };

export type Made =
  | { type: "made"; pending: Pending }
  /** This device has one that is allowed already. */
  | { type: "exists" }
  | { type: "declined" }
  | { type: "unsupported" };

const ALGORITHMS = new Map([[-7, "ES256"], [-257, "RS256"]]);

/** As the worker wants it. It becomes part of a command, so nothing that a shell or `ono` would read as something else. */
export const isName = (name: string): boolean => /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(name);

export async function make(name: string, known: readonly string[]): Promise<Made> {
  const random = (length: number) => crypto.getRandomValues(new Uint8Array(length));
  let credential: Credential | null;
  try {
    credential = await navigator.credentials.create({ publicKey: {
      rp: { id: location.hostname, name: "ono" },
      // At random: with the same ID, another app on localhost would replace this passkey by its own.
      user: { id: random(16), name: `ono (${name})`, displayName: `ono (${name})` },
      // Nobody checks the answer to it. What counts is that a person allows the key.
      challenge: random(32), attestation: "none",
      pubKeyCredParams: [...ALGORITHMS.keys()].map(alg => ({ type: "public-key", alg })),
      authenticatorSelection: { residentKey: "preferred", userVerification: "required" },
      excludeCredentials: known.map(id => ({ type: "public-key", id: decode(id) })),
    } });
  } catch (error) {
    if (error instanceof DOMException && error.name === "InvalidStateError") return { type: "exists" };
    if (error instanceof DOMException && error.name === "NotAllowedError") return { type: "declined" };
    return { type: "unsupported" };
  }
  if (!(credential instanceof PublicKeyCredential) || !(credential.response instanceof AuthenticatorAttestationResponse)) return { type: "unsupported" };
  const alg = ALGORITHMS.get(credential.response.getPublicKeyAlgorithm());
  const publicKey = credential.response.getPublicKey();
  if (alg === undefined || publicKey === null) return { type: "unsupported" };
  const { id } = credential;
  // The page is always http://localhost with a port, so the port says where it was made.
  return { type: "made", pending: { id, command: `ono local allow ${name} ${location.port}:${alg}:${id}:${encode(publicKey)}` } };
}

// ─── What this browser remembers ─────────────────────────────────────────────

// localStorage, since all tabs share the cookie. With a key for each tab, signing in on one would end the others.
export const SESSION_KEY = "ono-web.session";
const PENDING_KEY = "ono-web.passkey";

function load<T>(open: Open, key: string, parse: (get: ReturnType<typeof fields>) => T): T | null {
  try {
    return parse(fields(JSON.parse(open().getItem(key) ?? "null"), key));
  } catch {
    // Nothing stored, damaged, or storage is blocked.
    return null;
  }
}

function store(open: Open, key: string, value: object | null): void {
  try {
    if (value) open().setItem(key, JSON.stringify(value));
    else open().removeItem(key);
  } catch {
    // Storage is blocked or full. This page still works; a reload asks again.
  }
}

export const loadSession = (open: Open): LocalSession | null =>
  load(open, SESSION_KEY, get => ({ endpoint: location.origin, key: get("key", text) }));
export const storeSession = (open: Open, session: LocalSession | null): void => store(open, SESSION_KEY, session && { key: session.key });
export const loadPending = (open: Open): Pending | null =>
  load(open, PENDING_KEY, get => ({ id: get("id", text), command: get("command", text) }));
export const storePending = (open: Open, pending: Pending | null): void => store(open, PENDING_KEY, pending);
