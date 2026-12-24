// The two tools of ono-worker's public MCP endpoint that are needed here. It answers each POST with one JSON object and
// keeps no MCP session, so there is nothing to initialize.
import { fields, json, matching, Malformed } from "#pr-watch/parse";

/** duplicate: it had this one already. conflict: it had this ID with other words, so the news is known. */
export type Receipt = "delivered" | "duplicate" | "conflict";

export type Ono = {
  /** Null while the role is vacant. */
  orchestrator(projectId: string): Promise<string | null>;
  prompt(agentId: string, requestId: string, text: string): Promise<Receipt>;
};

/** The code is ono-worker's, such as agentUnavailable. */
export class Refused extends Error {
  readonly code: string;
  constructor(tool: string, code: string) {
    super(`${tool} was refused: ${code}`);
    this.code = code;
  }
}

type Post = (url: URL, init: { method: "POST"; headers: Record<string, string>; body: string; redirect: "error"; signal: AbortSignal }) =>
  Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

export function connect(url: URL, token: string, post: Post = fetch): Ono {
  let calls = 0;
  async function call(name: string, args: Record<string, unknown>): Promise<Record<string, unknown>> {
    const response = await post(url, {
      method: "POST", redirect: "error", signal: AbortSignal.timeout(45_000),
      headers: {
        authorization: `Bearer ${token}`, "content-type": "application/json",
        accept: "application/json, text/event-stream", "mcp-protocol-version": "2025-11-25",
      },
      body: JSON.stringify({ jsonrpc: "2.0", id: ++calls, method: "tools/call", params: { name, arguments: args } }),
    });
    if (!response.ok) throw new Error(`${name}: ono-worker answered ${response.status}`);
    const answer = fields(json(await response.text(), name), name);
    if (answer.error !== undefined) throw new Error(`${name}: ono-worker did not take the call`);
    const result = fields(answer.result, `${name}.result`);
    const content = fields(result.structuredContent, `${name}.structuredContent`);
    if (result.isError !== true) return content;
    throw new Refused(name, matching(/^\w{1,64}$/)(fields(content.error, `${name}.error`).code, `${name}.error.code`));
  }

  return {
    async orchestrator(projectId) {
      const { orchestrator } = fields((await call("projects_get", { projectId })).project, "project");
      if (orchestrator === "vacant") return null;
      return matching(/^[A-Za-z0-9_.:-]{1,128}$/)(fields(orchestrator, "project.orchestrator").id, "project.orchestrator.id");
    },
    async prompt(agentId, requestId, text) {
      try {
        const { duplicate } = await call("agents_prompt", { agentId, requestId, text });
        if (typeof duplicate !== "boolean") throw new Malformed("agents_prompt.duplicate must be true or false");
        return duplicate ? "duplicate" : "delivered";
      } catch (error) {
        if (error instanceof Refused && error.code === "idempotencyConflict") return "conflict";
        throw error;
      }
    },
  };
}
