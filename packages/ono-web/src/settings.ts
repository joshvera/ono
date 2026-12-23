// Where ono-worker is and the token for it. Kept in sessionStorage only, so closing the tab forgets both.
import { fields, text } from "#web/parse";

export type Credentials = { endpoint: string; token: string };
type Checked = { ok: true; value: Credentials } | { ok: false; field: "endpoint" | "token"; reason: string };

const KEY = "ono-web.credentials";
/** Not the storage itself: a browser that blocks it throws as soon as anyone asks for it. */
type Open = () => Storage;
const LOCAL = new Set(["localhost", "127.0.0.1"]);

/** The messages never repeat what was typed, since it may be the token in the wrong field. */
export function checkCredentials(endpoint: string, token: string): Checked {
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
  if (!/^[\x21-\x7e]+$/.test(token.trim())) return { ok: false, field: "token", reason: "Enter the viewer token, without spaces." };
  return { ok: true, value: { endpoint: url.origin, token: token.trim() } };
}

export function loadCredentials(open: Open): Credentials | null {
  try {
    const get = fields(JSON.parse(open().getItem(KEY) ?? "null"), "credentials");
    const checked = checkCredentials(get("endpoint", text), get("token", text));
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
