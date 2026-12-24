// The worker on one machine, without Cloudflare: the same Worker as index.ts, with ono-web on the same origin and passkeys for the person.
// It runs in plain workerd with config.capnp, on 127.0.0.1 and ::1 only. See docs/research/2026-12-23-local-stack.md.
import { introduce, recheck } from "#worker/access";
import worker from "#worker/index";
import { Malformed } from "#worker/parse";
import { loadPasskeys } from "#worker/passkeys";
import { KEY_HEADER, Sessions } from "#worker/sessions";

export { Account } from "#worker/account";

type Env = {
  /** As on Cloudflare. See access.ts. */
  ONO_ACCESS: string;
  /** Who may sign in to ono-web. See passkeys.ts. */
  ONO_PASSKEYS: string;
  /** ono-web's built files by path, from build:local. */
  WEB: Record<string, { type: string; body: string }>;
  ACCOUNTS: { getByName(name: string): { fetch(request: Request): Promise<Response> } };
};

/** Any port, because a forward may use another one. The name is what stops a page elsewhere whose own name leads here (DNS rebinding). */
const HOSTS = new Set(["localhost", "127.0.0.1"]);

/** An assertion has less than 2 kB. */
const LONGEST_BODY = 16_384;

const refuse = (status: number, code: string, headers: Record<string, string> = {}) =>
  Response.json({ error: { code } }, { status, headers: { "cache-control": "no-store", ...headers } });

const unauthorized = () => refuse(401, "unauthorized", { "www-authenticate": "Bearer" });

/** Made at the first request that needs it, since workerd has no random numbers before one. */
let sessions: Sessions | null = null;

/** Throws Malformed if ONO_PASSKEYS is. */
async function sessionsOf(env: Env): Promise<Sessions> {
  if (sessions !== null) return sessions;
  const passkeys = await loadPasskeys(env.ONO_PASSKEYS);
  // Another request may have been faster. There must be one secret, or the challenges of the other would be worth nothing.
  return sessions ??= new Sessions(passkeys);
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    if (!HOSTS.has(url.hostname)) return refuse(421, "unknown_host");
    const origin = request.headers.get("origin");
    if (origin !== null && origin !== url.origin) return refuse(403, "forbidden_origin");
    if (url.pathname !== "/mcp" && !url.pathname.startsWith("/api/")) return page(request, url, env);
    // As on Cloudflare: a token decides alone, whoever is signed in to the browser.
    if (request.headers.has("authorization")) return worker.fetch(request, env);
    try {
      return await person(request, url, env);
    } catch (error) {
      if (!(error instanceof Malformed)) throw error;
      // Nobody signs in until it is mended. Tokens still work.
      console.error(`ONO_PASSKEYS is wrong: ${error.message}`);
      return refuse(500, "misconfigured");
    }
  },
};

/** Throws Malformed if ONO_PASSKEYS is. */
async function person(request: Request, url: URL, env: Env): Promise<Response> {
  const sessions = await sessionsOf(env);
  switch (`${request.method} ${url.pathname}`) {
    case "POST /api/signin/options":
      return Response.json(await sessions.options(url.origin), { headers: { "cache-control": "no-store" } });
    case "POST /api/signin": return signIn(sessions, request, url.origin);
    case "POST /api/signout": {
      const cookie = await sessions.signOut(url.origin, request.headers);
      if (cookie !== null) return new Response(null, { status: 204, headers: { "set-cookie": cookie } });
      break;
    }
    default: {
      const principal = await sessions.principalOf(url.origin, request.headers);
      if (principal === null) break;
      const inner = introduce(request, principal);
      inner.headers.delete(KEY_HEADER);
      const response = await env.ACCOUNTS.getByName(principal.account).fetch(inner);
      return recheck(response, principal, async () => await sessions.principalOf(url.origin, request.headers) ?? unauthorized());
    }
  }
  return unauthorized();
}

async function signIn(sessions: Sessions, request: Request, origin: string): Promise<Response> {
  const body = await readUpTo(LONGEST_BODY, request);
  if (body === null) return refuse(413, "too_large");
  try {
    const result = await sessions.signIn(origin, body);
    if (result.type === "signed_in") {
      const { cookie, key, expires } = result;
      return Response.json({ key, expires }, { headers: { "set-cookie": cookie, "cache-control": "no-store" } });
    }
    // The page learns only that it failed. A person can find the reason here.
    console.warn(`A sign-in was refused: ${result.why}`);
    return refuse(401, "unauthorized");
  } catch (error) {
    if (error instanceof Malformed) return refuse(400, "invalid_request");
    throw error;
  }
}

/** Null if the body is longer. Anyone may sign in, so nobody gets to fill the memory, whatever length they announce. */
async function readUpTo(limit: number, { body }: Request): Promise<string | null> {
  if (body === null) return "";
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let length = 0;
  let source = "";
  while (true) {
    const { done, value } = await reader.read();
    if (done) return source + decoder.decode();
    length += value.length;
    if (length > limit) {
      await reader.cancel();
      return null;
    }
    source += decoder.decode(value, { stream: true });
  }
}

function page(request: Request, url: URL, { WEB }: Env): Response {
  if (request.method !== "GET" && request.method !== "HEAD") return refuse(405, "method_not_allowed", { allow: "GET, HEAD" });
  // Passkeys work on localhost only, and a browser keeps storage by origin. So there is one address for people.
  if (url.hostname !== "localhost") {
    url.hostname = "localhost";
    return new Response(null, { status: 307, headers: { location: url.href, "cache-control": "no-store" } });
  }
  const isAsset = url.pathname.startsWith("/assets/");
  // Every other path is a route of the app.
  const path = isAsset ? url.pathname : "/index.html";
  const file = Object.hasOwn(WEB, path) ? WEB[path] : undefined;
  if (!file) return refuse(404, "not_found");
  return new Response(file.body, { headers: {
    "content-type": file.type,
    // An asset has the hash of its content in its name.
    "cache-control": isAsset ? "public, max-age=31536000, immutable" : "no-cache",
    // Added to the policy in index.html. This page talks to its own worker only.
    "content-security-policy": "connect-src 'self'; frame-ancestors 'none'",
    "x-content-type-options": "nosniff",
  } });
}
