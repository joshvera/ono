// Pages of transcripts, which a host reads when somebody asks. They come on a connection of their own, so
// that nothing here can hold up supervision. What they say is passed on and kept nowhere.
import type {
  HistoryEnd, HistoryItem, HistoryProblem, HistoryReader, HistoryRefusal, HistoryReply, HistoryRequest, ToolStatus,
} from "ono-otp/contract";
import { flag, json, list, Malformed, nullable, object, oneOf, record, text } from "#worker/parse";
import type { Parse } from "#worker/parse";

/** Longer than onod looks for the end of a turn. */
export const READ_MS = 5_000;
/** onod's own are shorter. */
export const LONGEST_CURSOR = 512;

export type Read = {
  reader: HistoryReader; session: string; turn: string | null; from: HistoryEnd; cursor: string | null; limit: number;
};
export type Page = Omit<Extract<HistoryReply, { type: "page" }>, "type" | "id">;
type Answered = { type: "page"; page: Page } | { type: "problem"; reason: HistoryProblem };

/** What the hosts were asked for and have not answered. Lost with its connection, never sent again. */
export class Reads {
  readonly #waiting = new Map<string, { host: string; done: (answered: Answered) => void }>();

  async ask(host: string, read: Read, send: (request: HistoryRequest) => void): Promise<Answered> {
    const id = crypto.randomUUID();
    let timer: ReturnType<typeof setTimeout> | undefined;
    try {
      return await new Promise<Answered>(done => {
        this.#waiting.set(id, { host, done });
        timer = setTimeout(() => done({ type: "problem", reason: "timeout" }), READ_MS);
        send({ type: "read", id, ...read });
      });
    } finally {
      clearTimeout(timer);
      this.#waiting.delete(id);
    }
  }

  /** Only what this host was asked counts. A late answer has nobody waiting. */
  answer(host: string, reply: Exclude<HistoryReply, { type: "hello" }>): void {
    const asked = this.#waiting.get(reply.id);
    if (asked?.host !== host) return;
    if (reply.type === "refuse") return asked.done({ type: "problem", reason: reply.reason });
    const { items, cursor, partial } = reply;
    asked.done({ type: "page", page: { items, cursor, partial } });
  }

  /** The connection that they were asked on is gone. */
  drop(host: string): void {
    for (const asked of this.#waiting.values()) {
      if (asked.host === host) asked.done({ type: "problem", reason: "offline" });
    }
  }
}

const refusal = oneOf<HistoryRefusal>(
  "busy", "pending", "turn_unmapped", "stale_cursor", "denied", "unsupported", "too_large");
const words = object<{ text: string; truncated: boolean }>({ text, truncated: flag });
const tool = object<{ name: string; status: ToolStatus }>({ name: text, status: oneOf("ok", "error", "unknown") });

const item: Parse<HistoryItem> = (value, at) => {
  const known = object({ id: text, turn: nullable(text), message: nullable(text) })(value, at);
  const kind = oneOf("user", "assistant", "tool")(record(value, at).kind, `${at}.kind`);
  return kind === "tool" ? { ...known, kind, ...tool(value, at) } : { ...known, kind, ...words(value, at) };
};

export function parseHistoryReply(source: string): HistoryReply {
  const value = json(source);
  const at = "message";
  const { type } = record(value, at);
  switch (type) {
    case "hello": return { type, ...object({ viewer: flag, mcp: flag })(value, at) };
    case "page": return { type, ...object({ id: text, items: list(item), cursor: nullable(text), partial: flag })(value, at) };
    case "refuse": return { type, ...object({ id: text, reason: refusal })(value, at) };
    default: throw new Malformed("unknown message type");
  }
}
