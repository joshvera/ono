// MCP's Streamable HTTP transport without sessions or server-sent streams: one JSON-RPC message per
// POST, and one JSON answer. The tools are ono-mcp's.
import { callTool, toolDefinitions } from "ono-mcp";
import type { Otp } from "ono-otp/contract";
import { isRecord } from "#worker/parse";

// Newest first. Nothing used here differs between them.
const VERSIONS = ["2025-11-25", "2025-06-18", "2025-03-26"];

type Id = string | number;
type RpcError = { code: number; message: string };

const answer = (id: Id | null, body: { result: unknown } | { error: RpcError }, status = 200) =>
  Response.json({ jsonrpc: "2.0", id, ...body }, { status });

export async function handleMcp(request: Request, otp: Otp): Promise<Response> {
  if (request.method !== "POST") return new Response(null, { status: 405, headers: { allow: "POST" } });
  const version = request.headers.get("mcp-protocol-version");
  if (version !== null && !VERSIONS.includes(version)) {
    return answer(null, { error: { code: -32600, message: `Unsupported MCP-Protocol-Version: ${version}` } }, 400);
  }
  let message: unknown;
  try {
    message = await request.json();
  } catch {
    return answer(null, { error: { code: -32700, message: "The body must be JSON." } }, 400);
  }
  if (!isRecord(message) || message.jsonrpc !== "2.0" || typeof message.method !== "string") {
    return answer(null, { error: { code: -32600, message: "Expected one JSON-RPC 2.0 request." } }, 400);
  }
  const { id, method, params } = message;
  // A notification gets no answer.
  if (id === undefined) return new Response(null, { status: 202 });
  if (typeof id !== "string" && typeof id !== "number") {
    return answer(null, { error: { code: -32600, message: "id must be a string or a number." } }, 400);
  }
  switch (method) {
    case "initialize": {
      const asked = isRecord(params) ? params.protocolVersion : undefined;
      return answer(id, { result: {
        protocolVersion: VERSIONS.find(known => known === asked) ?? VERSIONS[0],
        capabilities: { tools: {} },
        serverInfo: { name: "ono", version: "0.1.0" },
      } });
    }
    case "ping": return answer(id, { result: {} });
    case "tools/list": return answer(id, { result: { tools: toolDefinitions } });
    case "tools/call": {
      const outcome = await callTool(otp, params);
      return answer(id, outcome.ok ? { result: outcome.result } : { error: outcome.error });
    }
    default: return answer(id, { error: { code: -32601, message: `Unknown method: ${method}` } });
  }
}
