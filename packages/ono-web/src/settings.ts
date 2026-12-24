// Where ono-worker is and how to get in. Kept in sessionStorage only, so closing the tab forgets both.
import { fields, nullable, text } from "#web/parse";

export type Credentials = {
  endpoint: string;
  /** Null to rely on the browser's Cloudflare Access session instead. */
  token: string | null;
};
/**
 * Signed in with a passkey at a local worker, which also serves this page. The key is one half of the session. The other is a cookie
 * that no page can read. See ono-worker's sessions.ts.
 */
export type LocalSession = { endpoint: string; key: string };
/** Whatever gets a request in. */
export type Access = Credentials | LocalSession;

export const isLocal = (access: Access): access is LocalSession => "key" in access;

type Checked = { ok: true; value: Credentials } | { ok: false; field: "endpoint" | "token"; reason: string };

const KEY = "ono-web.credentials";
/** Not the storage itself: a browser that blocks it throws as soon as anyone asks for it. */
type Open = () => Storage;
const LOCAL = new Set(["localhost", "127.0.0.1"]);

/** The worker for each place where ono-web is served behind Cloudflare Access. There, nobody has to enter anything. */
const WORKERS = new Map([["https://ono.joshvera.dev", "https://ono-api.joshvera.dev"]]);

export function defaultCredentials(origin: string): Credentials | null {
  const endpoint = WORKERS.get(origin);
  return endpoint === undefined ? null : { endpoint, token: null };
}

/** The worker sends the browser back here. On the way, Access asks whoever is not signed in. */
export const signInUrl = (endpoint: string): string => `${endpoint}/api/signin`;

/** A token travels alone. Without one, the browser adds the cookie of its Access session, or of its session with a local worker. */
export function proofOf(access: Access): { headers: Record<string, string>; credentials: RequestCredentials } {
  if (isLocal(access)) return { headers: { "ono-session-key": access.key }, credentials: "same-origin" };
  const { token } = access;
  return token === null ? { headers: {}, credentials: "include" } : { headers: { authorization: `Bearer ${token}` }, credentials: "omit" };
}

/**
 * An empty token means the Access session. The messages never repeat what was typed, since it may be the token in
 * the wrong field.
 */
export function checkCredentials(endpoint: string, token: string | null): Checked {
  const typed = endpoint.trim();
  const url = URL.parse(/^[a-z][a-z0-9+.-]*:\/\//i.test(typed) ? typed : `https://${typed}`);
  const bad = (reason: string): Checked => ({ ok: false, field: "endpoint", reason });
  if (typed === "" || !url) return bad("Enter the address of your worker, such as https://ono.example.com.");
  if (url.protocol !== "https:" && !(url.protocol === "http:" && LOCAL.has(url.hostname))) {
    return bad("Use https://. Plain http:// would send your token unencrypted, so it only works for localhost.");
  }
  if (url.username || url.password || url.pathname !== "/" || url.search || url.hash) {
    return bad("Enter only the address, without a path, a login or anything after it.");
  }
  const given = token?.trim() || null;
  if (given !== null && !/^[\x21-\x7e]+$/.test(given)) return { ok: false, field: "token", reason: "Enter the viewer token, without spaces." };
  return { ok: true, value: { endpoint: url.origin, token: given } };
}

export function loadCredentials(open: Open): Credentials | null {
  try {
    const get = fields(JSON.parse(open().getItem(KEY) ?? "null"), "credentials");
    const checked = checkCredentials(get("endpoint", text), get("token", nullable(text)));
    return checked.ok ? checked.value : null;
  } catch {
    // Nothing stored, damaged, or storage is blocked. Ask again.
    return null;
  }
}

export function storeCredentials(open: Open, credentials: Credentials | null): void {
  try {
    if (credentials) open().setItem(KEY, JSON.stringify(credentials));
    else open().removeItem(KEY);
  } catch {
    // Storage is blocked or full. This page still works; a reload asks again.
  }
}
