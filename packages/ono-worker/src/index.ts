// The Worker in front: who is calling, and which account's Durable Object answers.
import { authenticate, introduce, parseAccess, recheck } from "#worker/access";
import type { Principal } from "#worker/access";
import { assertionOf, parseCloudflareAccess, signIn, SigningKeys, Unavailable } from "#worker/cloudflare-access";
import { Malformed } from "#worker/parse";

export { Account } from "#worker/account";

type Env = {
  /** Secret. See access.ts. */
  ONO_ACCESS: string;
  /** Secret. See cloudflare-access.ts. Without it, only tokens get in. */
  CF_ACCESS?: string;
  /** Where ono-web is served, if it is not here. The only other origin a browser may call from. */
  WEB_ORIGIN?: string;
  ACCOUNTS: { getByName(name: string): { fetch(request: Request): Promise<Response> } };
};

const refuse = (status: number, code: string, headers: Record<string, string> = {}) =>
  Response.json({ error: { code } }, { status, headers });

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const origin = request.headers.get("origin");
    const isOwn = origin === null || origin === new URL(request.url).origin;
    if (!isOwn && origin !== env.WEB_ORIGIN) return refuse(403, "forbidden_origin");
    const response = request.method === "OPTIONS" ? new Response(null, { status: 204 }) : await route(request, env);
    // An upgraded response carries its socket and cannot be copied.
    if (isOwn || response.status === 101) return response;
    const shared = new Response(response.body, response);
    shared.headers.set("access-control-allow-origin", origin);
    // For the cookie of Cloudflare Access. Browsers accept it only with an exact origin, never with "*".
    shared.headers.set("access-control-allow-credentials", "true");
    shared.headers.set("access-control-allow-headers", "authorization, cf-access-jwt-assertion, content-type, mcp-protocol-version");
    shared.headers.set("access-control-allow-methods", "GET, POST");
    shared.headers.set("access-control-max-age", "86400");
    shared.headers.append("vary", "origin");
    return shared;
  },
};

async function route(request: Request, env: Env): Promise<Response> {
  // Where ono-web sends a person to sign in. Access stops them on the way here, and this sends them back.
  if (env.WEB_ORIGIN && request.method === "GET" && new URL(request.url).pathname === "/api/signin") {
    return new Response(null, { status: 303, headers: { location: env.WEB_ORIGIN, "cache-control": "no-store" } });
  }
  const principal = await identify(request, env);
  if (principal instanceof Response) return principal;
  // The account comes from the token or JWT alone. Nothing else in the request can name another.
  const response = await env.ACCOUNTS.getByName(principal.account).fetch(introduce(request, principal));
  return recheck(response, principal, () => identify(request, env));
}

/** Kept while this isolate lives. There is one team, unless CF_ACCESS changes. */
const signingKeys = new Map<string, SigningKeys>();

function keysOf(teamDomain: string): SigningKeys {
  const keys = signingKeys.get(teamDomain) ?? new SigningKeys(teamDomain);
  signingKeys.set(teamDomain, keys);
  return keys;
}

async function identify(request: Request, env: Env): Promise<Principal | Response> {
  const unauthorized = () => refuse(401, "unauthorized", { "www-authenticate": "Bearer" });
  const grants = parseAccess(env.ONO_ACCESS);
  const authorization = request.headers.get("authorization");
  // A token decides alone. A wrong one is refused, whoever is signed in to the browser.
  if (authorization !== null) return await authenticate(grants, authorization) ?? unauthorized();
  const assertion = assertionOf(request);
  if (assertion === null || env.CF_ACCESS === undefined) return unauthorized();
  try {
    const access = parseCloudflareAccess(env.CF_ACCESS);
    const verdict = await signIn(access, keysOf(access.teamDomain), assertion);
    switch (verdict.type) {
      case "viewer": return verdict.principal;
      case "unauthorized": return unauthorized();
      case "forbidden": return refuse(403, "forbidden");
    }
  } catch (error) {
    // Nobody gets in this way until it is mended. Tokens still work.
    if (error instanceof Malformed) {
      console.error(`CF_ACCESS is wrong: ${error.message}`);
      return refuse(500, "misconfigured");
    }
    if (error instanceof Unavailable) {
      console.error(`No signing keys from Cloudflare Access: ${error.message}`);
      return refuse(503, "access_unavailable");
    }
    throw error;
  }
}
