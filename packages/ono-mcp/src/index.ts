// The tools ono-worker serves over MCP. Transport, sign-in and access checks belong to the worker.
import type { Otp } from "ono-otp/contract";
import { adoptionTools } from "#src/adoption";
import { agentTools, extensionTools } from "#src/agents";
import { elicitationTools } from "#src/elicitation";
import type { ToolResult } from "#src/errors";
import { hostTools } from "#src/hosts";
import { projectTools } from "#src/projects";
import { isRecord } from "#src/schema";
import { supervisionTools } from "#src/supervision";
import { timerTools } from "#src/timers";
import type { Tool, ToolDefinition } from "#src/tool";

export { adoptionIssue, explainAdoption } from "#src/adoption";
export type { ToolError, ToolResult } from "#src/errors";
export type { ToolDefinition } from "#src/tool";

const tools: ReadonlyMap<string, Tool> = new Map(
  [...hostTools, ...agentTools, ...supervisionTools, ...projectTools, ...timerTools, ...elicitationTools, ...extensionTools, ...adoptionTools]
    .map((tool) => [tool.definition.name, tool]),
);

export const toolDefinitions: readonly ToolDefinition[] = [...tools.values()].map(({ definition }) => definition);

// A malformed call is a JSON-RPC error. A tool that ran and refused is a result with isError.
export type CallOutcome =
  | { ok: true; result: ToolResult }
  | { ok: false; error: { code: -32602; message: string } };

function invalidParams(message: string): CallOutcome {
  return { ok: false, error: { code: -32602, message } };
}

export async function callTool(otp: Otp, params: unknown): Promise<CallOutcome> {
  if (!isRecord(params) || typeof params.name !== "string") return invalidParams("tools/call requires params.name");
  const args = params.arguments ?? {};
  if (!isRecord(args)) return invalidParams("tools/call params.arguments must be an object");
  const tool = tools.get(params.name);
  if (!tool) return invalidParams(`Unknown tool: ${params.name}`);
  return { ok: true, result: await tool.call(otp, args) };
}
