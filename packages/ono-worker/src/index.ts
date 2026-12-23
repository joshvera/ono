// The Worker in front: who is calling, and which account's Durable Object answers.
import { authenticate, introduce, parseAccess } from "#worker/access";

export { Account } from "#worker/account";

type Env = {
  /** Secret. See access.ts. */
  ONO_ACCESS: string;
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
    shared.headers.set("access-control-allow-headers", "authorization, content-type, mcp-protocol-version");
    shared.headers.set("access-control-allow-methods", "GET, POST");
    shared.headers.set("access-control-max-age", "86400");
    shared.headers.append("vary", "origin");
    return shared;
  },
};

async function route(request: Request, env: Env): Promise<Response> {
  const principal = await authenticate(parseAccess(env.ONO_ACCESS), request.headers.get("authorization"));
  if (!principal) return refuse(401, "unauthorized", { "www-authenticate": "Bearer" });
  // The account comes from the token alone. Nothing in the request can name another.
  return env.ACCOUNTS.getByName(principal.account).fetch(introduce(request, principal));
}
