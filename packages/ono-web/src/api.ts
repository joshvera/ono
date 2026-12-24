// A person's decisions, sent to ono-worker. Nothing is assumed from the answer: the next View shows what happened.
// And transcripts, which are no part of a View: a machine reads them when a person asks.
import type { Clear, SettleAction, ToolStatus, Unresolved } from "ono-otp/contract";
import { fields, flag, isRecord, keyOf, list, Malformed, optional, record, text } from "#web/parse";
import type { Parse } from "#web/parse";
import { proofOf } from "#web/settings";
import type { Access } from "#web/settings";

type Failed =
  | { type: "refused"; message: string }
  /** No usable answer. A decision may or may not have been stored. */
  | { type: "unknown" };
export type Outcome = { type: "done" } | Failed;

export type TranscriptItem = { id: string } & (
  | { kind: "user" | "assistant"; text: string; isCut: boolean }
  | { kind: "tool"; name: string; status: ToolStatus }
);
/** older is the cursor of the page before this one. isPartial: something is missing that no page brings. */
export type TranscriptPage = { type: "page"; items: readonly TranscriptItem[]; older: string | null; isPartial: boolean };

export type Answer = { action: "accept"; content?: Record<string, unknown> } | { action: "decline" | "cancel" };

export type Adoption = { agentId: string; name?: string; projectId?: string; orchestrator?: true };

// Longer than the worker itself waits for a machine.
const PATIENCE_MS = 35_000;

const REFUSALS = new Map([
  ["stale_attempt", "Someone was faster, or this delivery changed. The list shows how it is now."],
  ["stale_clear", "This tab changed since you looked. The list shows how it is now."],
  ["not_found", "This no longer exists."],
  ["already_answered", "This was answered elsewhere, or nobody waits for it any more."],
  ["unauthorized", "The worker no longer accepts your token or sign-in."],
  ["forbidden", "You may not decide this. It takes a viewer."],
]);

export class Api {
  readonly #credentials: Access;
  readonly #fetch: typeof fetch;
  readonly #onUnauthorized: () => void;

  constructor(credentials: Access, request: typeof fetch = (...args) => fetch(...args), onUnauthorized = () => {}) {
    this.#credentials = credentials;
    this.#fetch = request;
    this.#onUnauthorized = onUnauthorized;
  }

  /** seen is the session's last event on the page when the person decided. A later turn makes the machine ask again. */
  settle(key: Unresolved, action: SettleAction, seen: number): Promise<Outcome> {
    return this.#post("/api/settle", { ...key, action, seen }, () => ({ type: "done" }));
  }

  /** Only after the person has said that no turn is about to start. It can delete what is in the composer. */
  clear(clear: Clear): Promise<Outcome> {
    return this.#post("/api/clear", clear, () => ({ type: "done" }));
  }

  answer(request: string, answer: Answer): Promise<Outcome> {
    return this.#post(`/api/questions/${encodeURIComponent(request)}`, answer, () => ({ type: "done" }));
  }

  /**
   * "assign" fills a vacant role and is refused if someone filled it first. "promote" hands it over.
   * The revision refuses either one if projects changed since the view.
   */
  orchestrate(args: { projectId: string; session: string; mode: "assign" | "promote"; revision: number }): Promise<Outcome> {
    return this.#call("projects_orchestrate", args);
  }

  /** Without a name the agent is called what its tab says. The role is refused if someone has it by now. */
  adopt(args: Adoption): Promise<Outcome> {
    return this.#call("agents_adopt", args);
  }

  /** The newest page of a session's transcript, or the one before it. */
  transcript(agentId: string, cursor: string | null): Promise<TranscriptPage | Failed> {
    return this.#tool("agents_history", { agentId, ...(cursor === null ? {} : { cursor }) }, transcriptPage);
  }

  #call(name: string, args: Record<string, unknown>): Promise<Outcome> {
    return this.#tool<Outcome>(name, args, () => ({ type: "done" }));
  }

  #tool<T>(name: string, args: Record<string, unknown>, read: (content: unknown) => T): Promise<T | Failed> {
    return this.#post("/mcp", { jsonrpc: "2.0", id: 1, method: "tools/call", params: { name, arguments: args } },
      answer => toolOutcome(answer, read));
  }

  async #post<T>(path: string, body: unknown, read: (answer: unknown) => T): Promise<T | Failed> {
    try {
      const { headers, credentials } = proofOf(this.#credentials);
      const response = await this.#fetch(this.#credentials.endpoint + path, {
        method: "POST", headers: { ...headers, "content-type": "application/json" },
        body: JSON.stringify(body), signal: AbortSignal.timeout(PATIENCE_MS),
        cache: "no-store", credentials, redirect: "error", referrerPolicy: "no-referrer",
      });
      if (response.status >= 500) return { type: "unknown" };
      if (response.status === 401) this.#onUnauthorized();
      const answer: unknown = await response.json();
      return response.ok ? read(answer) : refusal(answer);
    } catch {
      return { type: "unknown" };
    }
  }
}

function refusal(answer: unknown): Failed {
  const { error } = record(answer, "answer");
  const code = fields(error, "error")("code", text);
  return { type: "refused", message: REFUSALS.get(code) ?? `The worker refused this (${code}).` };
}

function toolOutcome<T>(answer: unknown, read: (content: unknown) => T): T | Failed {
  const { result } = record(answer, "answer");
  // A JSON-RPC error means that the tool never ran.
  if (result === undefined) return { type: "refused", message: "The worker does not offer this action." };
  const { isError, structuredContent } = record(result, "result");
  if (isError !== true) {
    if (!isRecord(structuredContent)) throw new Malformed("the result must have content");
    return read(structuredContent);
  }
  const get = fields(record(structuredContent, "result").error, "error");
  return get("retry", text) === "unknown" ? { type: "unknown" } : { type: "refused", message: get("message", text) };
}

const KINDS: Record<TranscriptItem["kind"], true> = { user: true, assistant: true, tool: true };
const TOOL_STATUS: Record<ToolStatus, true> = { ok: true, error: true, unknown: true };

const transcriptItem: Parse<TranscriptItem> = (value, at) => {
  const get = fields(value, at);
  const id = get("id", text);
  const kind = get("kind", keyOf(KINDS));
  if (kind === "tool") return { id, kind, name: get("name", text), status: get("status", keyOf(TOOL_STATUS)) };
  return { id, kind, text: get("text", text), isCut: get("truncated", optional(flag)) ?? false };
};

function transcriptPage(content: unknown): TranscriptPage {
  const get = fields(content, "page");
  return {
    type: "page", items: get("items", list(transcriptItem)), older: get("nextCursor", optional(text)),
    isPartial: get("partial", optional(flag)) ?? false,
  };
}
