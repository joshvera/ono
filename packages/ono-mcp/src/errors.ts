import type { ContractError, HistoryProblem } from "ono-otp/contract";
import type { Issue } from "#src/schema";
import { wireAgent } from "#src/wire";

// Axo's tool families spell the same failure differently. Orchestrators match on these codes.
export type Family = "agents" | "projects" | "extension" | "elicitation";
export type Retry = "safe" | "never" | "unknown" | "afterBackoff";
export type ToolError = { code: string; message: string; retry: Retry; data?: Record<string, unknown>; details?: Record<string, unknown> };

export type ToolResult = {
  content: { type: "text"; text: string }[];
  structuredContent: Record<string, unknown>;
  isError?: true;
};

type Reason =
  | { type: "contract"; error: ContractError }
  | { type: "issue"; issue: Issue }
  // The call to ono-otp itself failed. A command may still have been applied.
  | { type: "lost"; command: boolean }
  // The change was applied but its result could not be read back.
  | { type: "unread" }
  // No machine could be chosen for the call, so nothing was sent.
  | { type: "noTarget"; message: string }
  | { type: "unknownAgent"; id: string }
  | { type: "unknownSubmission" }
  | { type: "malformed"; what: string };

export class ToolFailure extends Error {
  readonly reason: Reason;
  constructor(reason: Reason) {
    super(reason.type);
    this.reason = reason;
  }
}

export function invalid(path: string, reason: string): ToolFailure {
  return new ToolFailure({ type: "issue", issue: { path, reason, kind: "argument" } });
}

type Codes = {
  invalid: string; limit: string; agent: string; forbidden: string; conflict: string;
  unavailable: string; busy: string; unsupported: string; internal: string; later: Retry;
};

const CODES: Record<Family, Codes> = {
  agents: {
    invalid: "unsupported", limit: "limitExceeded", agent: "unknownAgent", forbidden: "forbidden", conflict: "busy",
    unavailable: "agentUnavailable", busy: "busy", unsupported: "unsupported", internal: "internal", later: "safe",
  },
  projects: {
    invalid: "invalid_argument", limit: "invalid_argument", agent: "not_found", forbidden: "forbidden", conflict: "conflict",
    unavailable: "unavailable", busy: "unavailable", unsupported: "invalid_argument", internal: "internal", later: "safe",
  },
  extension: {
    invalid: "invalid_argument", limit: "invalid_argument", agent: "unknownAgent", forbidden: "forbidden", conflict: "agentUnavailable",
    unavailable: "agentUnavailable", busy: "agentUnavailable", unsupported: "invalid_argument", internal: "internal", later: "afterBackoff",
  },
  elicitation: {
    invalid: "invalid_argument", limit: "invalid_argument", agent: "invalid_argument", forbidden: "forbidden", conflict: "target_unavailable",
    unavailable: "target_unavailable", busy: "target_unavailable", unsupported: "invalid_argument", internal: "internal", later: "afterBackoff",
  },
};

const HISTORY: Record<HistoryProblem, ToolError> = {
  offline: { code: "agentUnavailable", retry: "safe", message: "The agent's machine is offline." },
  unconnected: {
    code: "agentUnavailable", retry: "safe",
    message: "The agent's machine is online, but has no connection for transcripts. It is still connecting, its onod cannot read its config.json, or its onod is older and has them turned off.",
  },
  timeout: { code: "agentUnavailable", retry: "safe", message: "The agent's machine did not answer in time." },
  busy: { code: "busy", retry: "afterBackoff", message: "The agent's machine is busy with other transcripts." },
  pending: { code: "historyPending", retry: "afterBackoff", message: "The turn still runs, or its end is not written yet." },
  turn_unmapped: {
    code: "turnUnmapped", retry: "never",
    message: "It is not certain what belongs to this turn. Read the session without turnId.",
  },
  stale_cursor: {
    code: "staleCursor", retry: "never",
    message: "The transcript has changed, or the cursor is from another read. Start again without a cursor.",
  },
  denied: {
    code: "forbidden", retry: "never",
    message: "Transcripts are turned off on the agent's machine for this kind of reader. A person can allow it in its config.json.",
  },
  unsupported: { code: "unsupported", retry: "never", message: "The agent has no transcript that ono can read." },
  too_large: { code: "limitExceeded", retry: "never", message: "The transcript is too large to read this from it." },
};

function contractError(tool: string, family: Family, error: ContractError): ToolError {
  const codes = CODES[family];
  switch (error.code) {
    case "already_exists":
    case "archived":
    case "not_a_member":
    case "session_in_other_project":
    case "forbidden":
    case "idempotencyConflict":
      return { code: error.code, retry: "never", message: {
        already_exists: "A project with this name already exists.",
        archived: "Restore this project first.",
        not_a_member: "Only a project member can be promoted.",
        session_in_other_project: "The session belongs to another project.",
        forbidden: "The session does not belong to the specified project.",
        idempotencyConflict: "This key was already used with different arguments.",
      }[error.code] };
    case "not_found":
      switch (error.resource) {
        case "host":
          return {
            code: family === "agents" ? codes.unavailable : codes.invalid,
            message: `Unknown machine "${error.id}". Call hosts_list to see valid machines.`, retry: "never",
          };
        case "project": {
          // Axo's agents_create alone answers invalidArgument here.
          const agents = tool === "agents_create" ? "invalidArgument" : codes.invalid;
          return { code: family === "projects" ? "not_found" : agents, message: "Project not found.", retry: "never" };
        }
        case "session":
          return { code: codes.agent, message: "Unknown agent.", retry: "never" };
        case "submission":
          return { code: "unknownSubmission", message: "Unknown submission.", retry: "never" };
        case "supervision":
          return { code: codes.invalid, message: "Unknown supervision.", retry: "never" };
      }
    // Every resource above returns.
    case "already_managed":
      return {
        code: error.code, retry: "never", data: { agent: wireAgent(error.session), projectId: error.session.assignment.projectId },
        message: "ono has this agent already, and not as asked. agents_update, projects_move, projects_orchestrate and agents_supervise change it.",
      };
    case "orchestrator_protected":
      if (tool === "agents_adopt") {
        return {
          code: codes.forbidden, retry: "never",
          message: "This project has an orchestrator. Adopt the agent without the role, then hand it over with projects_orchestrate.",
        };
      }
      return {
        code: codes.forbidden, retry: "never",
        message: "This session orchestrates a project. Choose another orchestrator with projects_orchestrate first.",
      };
    case "session_ended":
      // Only an agent that ono opened can be woken.
      if (tool === "agents_adopt") return { code: codes.unavailable, message: "The agent has ended.", retry: "never" };
      return { code: codes.unavailable, message: "The agent has ended. Reopen it with agents_wake.", retry: "never" };
    case "host_offline":
      // Axo's extensions do not route to an offline machine, so its agents are unknown to them.
      if (family === "extension") return { code: codes.agent, message: "No such agent on an online machine.", retry: "never" };
      return { code: codes.unavailable, message: "The agent's machine is currently offline.", retry: codes.later };
    case "too_many_timers":
      return {
        code: error.code, retry: "never",
        message: `This project has ${error.limit} timers, which is the most. Cancel one with projects_timer_cancel first.`,
      };
    case "mailbox_full":
      return { code: codes.busy, message: "Agent queue is full.", retry: codes.later };
    case "revision_conflict":
      return {
        code: codes.conflict, message: "Projects changed. Refresh and try again.", retry: codes.later,
        details: { currentRevision: error.current },
      };
    case "busy":
      return {
        code: codes.busy, message: `The agent cannot take a turn now (${error.state}).`, retry: codes.later,
        data: { state: error.state },
      };
    case "invalid_argument":
      return { code: codes.invalid, message: `${error.field}: ${error.reason}`, retry: "never" };
    case "unsupported":
      // Axo's wake has no such answer. The machine is what has to change here, not the arguments.
      return { code: tool === "agents_wake" ? "unsupported" : codes.unsupported, message: error.reason, retry: "never" };
    case "unavailable":
      return { code: codes.unavailable, message: error.reason, retry: codes.later };
    case "history":
      return HISTORY[error.reason];
    // These answer host reports. Reaching a tool call means ono-otp is at fault.
    case "sequence_gap":
    case "stale_attempt":
    case "stale_clear":
      return { code: codes.internal, message: `Unexpected ${error.code} from ono-otp.`, retry: "unknown" };
  }
}

export function toToolError(tool: string, family: Family, { reason }: ToolFailure): ToolError {
  const codes = CODES[family];
  switch (reason.type) {
    case "contract":
      return contractError(tool, family, reason.error);
    case "issue": {
      const { path, reason: text, kind, unknownKeys } = reason.issue;
      if (unknownKeys && path === "") {
        // Axo checks names before it picks a family, so agents_* extensions answer unsupported.
        const code = tool.startsWith("agents_") ? "unsupported" : codes.invalid;
        return { code, message: text.replace("argument(s)", `argument(s) for ${tool}`), retry: "never" };
      }
      if (kind === "agent") return { code: codes.agent, message: `Unknown agent: ${path} ${text}.`, retry: "never" };
      return { code: kind === "limit" ? codes.limit : codes.invalid, message: `${path || "arguments"} ${text}.`, retry: "never" };
    }
    case "lost":
      return reason.command
        ? { code: codes.internal, message: "Could not confirm whether the change was applied.", retry: "unknown" }
        : { code: codes.unavailable, message: "The account directory is unavailable.", retry: codes.later };
    case "unread":
      return {
        code: codes.internal, retry: "unknown",
        message: "The change was applied, but its result could not be read. Read it before trying again.",
      };
    case "noTarget":
      return { code: "target_unavailable", message: reason.message, retry: "afterBackoff" };
    case "unknownAgent":
      return { code: codes.agent, message: `Unknown agent "${reason.id}". Expected <host>:<sessionId>.`, retry: "never" };
    case "unknownSubmission":
      return { code: "unknownSubmission", message: "Unknown submission.", retry: "never" };
    case "malformed":
      return { code: codes.internal, message: `ono-otp returned malformed ${reason.what}.`, retry: "unknown" };
  }
}

export function success(structuredContent: Record<string, unknown>, record?: string): ToolResult {
  return { content: [{ type: "text", text: JSON.stringify(structuredContent) + (record ? "\n" + record : "") }], structuredContent };
}

export function failure(error: ToolError): ToolResult {
  return { isError: true, ...success({ error }) };
}
