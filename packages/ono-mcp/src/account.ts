import type { Commands, Host, Otp, Queries, Result, Session } from "ono-otp/contract";
import { ToolFailure } from "#src/errors";
import { parseAddress } from "#src/wire";

const PAGE = 100;
export const OPEN_STATUSES = ["starting", "idle", "working", "input_required", "unavailable"] as const;
export const STATUSES = [...OPEN_STATUSES, "archived"] as const;

// ono-otp behind ToolFailure, with the reads that several tools share. Holds no state.
export class Account {
  readonly #otp: Otp;
  constructor(otp: Otp) {
    this.#otp = otp;
  }

  async query<K extends keyof Queries>(name: K, args: Queries[K]["args"]): Promise<Queries[K]["value"]> {
    return unwrap(this.#otp.query(name, args), false);
  }

  async command<K extends keyof Commands>(name: K, args: Commands[K]["args"]): Promise<Commands[K]["value"]> {
    return unwrap(this.#otp.command(name, args), true);
  }

  hosts(): Promise<readonly Host[]> {
    return this.query("hosts_list", undefined);
  }

  // An address names a host as well. Refuse one that names the wrong host.
  async session(address: string): Promise<Session> {
    const parsed = parseAddress(address);
    if (!parsed) throw new ToolFailure({ type: "unknownAgent", id: address });
    const session = await this.query("agents_get", { agentId: parsed.id });
    if (session.host !== parsed.host) throw new ToolFailure({ type: "unknownAgent", id: address });
    return session;
  }

  async sessions(filter: { projectId?: string; status: readonly string[] }): Promise<Session[]> {
    const found: Session[] = [];
    const seen = new Set<string>();
    let cursor: string | null = null;
    do {
      const page: Queries["agents_list"]["value"] = await this.query("agents_list", {
        ...filter, limit: PAGE, ...(cursor === null ? {} : { cursor }),
      });
      found.push(...page.items);
      cursor = page.cursor;
      if (cursor !== null && seen.has(cursor)) throw new ToolFailure({ type: "malformed", what: "pagination" });
      if (cursor !== null) seen.add(cursor);
    } while (cursor !== null);
    return found;
  }
}

async function unwrap<T>(answer: Promise<Result<T>>, command: boolean): Promise<T> {
  let result: Result<T>;
  try {
    result = await answer;
  } catch {
    throw new ToolFailure({ type: "lost", command });
  }
  if (!result.ok) throw new ToolFailure({ type: "contract", error: result.error });
  return result.value;
}

// After a commit, a failed read must not look like a refused change.
export async function readBack<T>(read: () => Promise<T>): Promise<T> {
  try {
    return await read();
  } catch (error) {
    if (error instanceof ToolFailure) throw new ToolFailure({ type: "unread" });
    throw error;
  }
}

export async function optional<T>(read: () => Promise<T>): Promise<T | null> {
  try {
    return await read();
  } catch (error) {
    if (error instanceof ToolFailure) return null;
    throw error;
  }
}
