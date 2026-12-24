// Who may talk to which account. A person can also sign in without a token, see cloudflare-access.ts.
// The ONO_ACCESS secret lists the SHA-256 of every token, never a token itself. Taking an entry out revokes its token. `pnpm --filter ono-worker token` makes both halves.
import { isRecord, json, list, Malformed, object, oneOf, text } from "#worker/parse";
import type { Parse } from "#worker/parse";

export type Principal =
  /** An orchestrator's MCP configuration. It cannot do what only a person may. */
  | { account: string; role: "mcp" }
  /** The person, in ono-web. */
  | { account: string; role: "viewer" }
  /** onod on this one host. */
  | { account: string; role: "host"; host: string };

type Grant = { principal: Principal; sha256: Uint8Array };

// Goes into addresses such as <host>:<session>, workspaces, headers and URLs.
export const accountName: Parse<string> = (value, at) => {
  const given = text(value, at);
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/.test(given)) throw new Malformed(`${at} must be letters, digits, ".", "_" or "-"`);
  return given;
};

const sha256: Parse<Uint8Array> = (value, at) => {
  const hex = text(value, at);
  if (!/^[0-9a-f]{64}$/.test(hex)) throw new Malformed(`${at} must be a SHA-256 in lowercase hex`);
  return Uint8Array.from(hex.match(/../g) ?? [], byte => Number.parseInt(byte, 16));
};

const principal: Parse<Principal> = (value, at) => {
  const { account, role } = object({ account: accountName, role: oneOf("mcp", "viewer", "host") })(value, at);
  if (role !== "host") return { account, role };
  return { account, role, host: accountName(isRecord(value) ? value.host : undefined, `${at}.host`) };
};

const grant: Parse<Grant> = (value, at) => ({
  principal: principal(value, at), sha256: object({ sha256 })(value, at).sha256,
});

/** Throws Malformed if any entry is wrong, so that a typo never leaves half a list in force. */
export const parseAccess = (secret: string): readonly Grant[] => list(grant)(json(secret), "ONO_ACCESS");

/** Takes as long for a wrong token as for a right one, wherever they differ and wherever it is listed. */
export async function authenticate(grants: readonly Grant[], header: string | null): Promise<Principal | null> {
  const token = /^Bearer +([^\s]+)$/i.exec(header ?? "")?.[1];
  if (token === undefined) return null;
  const digest = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(token)));
  let found: Principal | null = null;
  for (const { principal, sha256 } of grants) {
    if (isEqual(digest, sha256)) found = principal;
  }
  return found;
}

function isEqual(a: Uint8Array, b: Uint8Array): boolean {
  let difference = a.length ^ b.length;
  for (const [index, byte] of a.entries()) difference |= byte ^ (b[index] ?? 0);
  return difference === 0;
}

// ─── From the Worker to its Durable Object ───────────────────────────────────

const HEADER = "ono-principal";

/** Replaces whatever the caller put there. The token or JWT itself goes no further. */
export function introduce(request: Request, principal: Principal): Request {
  const inner = new Request(request);
  inner.headers.set(HEADER, JSON.stringify(principal));
  for (const secret of ["authorization", "cookie", "cf-access-jwt-assertion"]) inner.headers.delete(secret);
  return inner;
}

/** On an answer with text from a transcript, from the Durable Object to the Worker in front. */
export const RECHECK_HEADER = "ono-recheck";

/**
 * Reading a transcript takes a while, and only the Worker in front can tell whether the caller may still
 * ask. Other answers go out as they are, or a change that was made would look refused.
 */
export async function recheck(
  response: Response, asked: Principal, identify: () => Promise<Principal | Response>,
): Promise<Response> {
  if (!response.headers.has(RECHECK_HEADER)) return response;
  const now = await identify();
  if (now instanceof Response) return now;
  if (now.account !== asked.account || now.role !== asked.role) return Response.json({ error: { code: "forbidden" } }, { status: 403 });
  // The headers of an answer from a Durable Object cannot be changed.
  const open = new Response(response.body, response);
  open.headers.delete(RECHECK_HEADER);
  return open;
}

export const introduced = (request: Request): Principal => principal(json(request.headers.get(HEADER) ?? ""), HEADER);
