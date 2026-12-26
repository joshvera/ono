// How an agent asks run-watch. Everything that would make a request wait for nothing is found out here, while the agent
// is still there to read it: once something is written down, the agent is told.
import type { Gh } from "#pr-watch/github";
import type { Agents } from "#pr-watch/ono";
import { fields, json } from "#pr-watch/parse";
import type { Request, Requests } from "#pr-watch/requests";
import { latestAttempt, readEnd, readFailedJob } from "#pr-watch/runs";

const MINUTE = 60_000;

export type AskDeps = {
  requests: Requests; gh: Gh; ono: Agents; now(): number; newId(): string;
  /** Of pr-watch. */
  intervalSeconds: number;
};
/** Without an attempt it is about the latest one. */
export type Wish = Pick<Request, "repo" | "run" | "until" | "agentId"> & { attempt?: number };
/** Either there is a request now, or what it would wait for has happened already. */
export type Asked = { request: Request } | { attempt: number; facts: string };

/** Throws, and writes nothing, if nobody could be told. */
export async function ask({ requests, gh, ono, now, newId, intervalSeconds }: AskDeps, wish: Wish): Promise<Asked> {
  const looks = await requests.looks();
  if (looks === null || now() - looks.lookedAt > Math.max(5 * MINUTE, 3_000 * intervalSeconds)) {
    const last = looks === null ? "It has never looked" : `It last looked ${Math.floor((now() - looks.lookedAt) / MINUTE)} minutes ago`;
    throw new Error(`pr-watch does not run, or is older than run-watch. ${last}, so nobody would tell you`);
  }
  if (!await ono.isLive(wish.agentId)) throw new Error(`ono-worker has no open agent ${wish.agentId}`);
  const attempt = wish.attempt ?? await latestAttempt(gh, wish);
  const about = { ...wish, attempt };
  const news = await readEnd(gh, about) ?? (wish.until === "failure" ? await readFailedJob(gh, about) : null);
  if (news !== null) return { attempt, facts: news.facts };
  const same = (await requests.list()).requests.find(one => one.repo.toLowerCase() === wish.repo.toLowerCase()
    && one.run === wish.run && one.attempt === attempt && one.until === wish.until && one.agentId === wish.agentId);
  if (same !== undefined) return { request: same };
  const request = { ...about, id: newId(), askedAt: now() };
  await requests.add(request);
  return { request };
}

/** They name the conversation to their tools, so without a name this is not one of them. */
const NAMING: ReadonlySet<unknown> = new Set(["claude", "codex"]);

/**
 * The session whose tool this process is, from what `ono ls --json` prints. The harness's own name for the conversation
 * decides. With two of them, one harness runs inside the other, and nothing says which one asks. REX_BLOCK counts only
 * for a harness that gives no name, because a daemon that several tabs share has that of the first tab.
 */
export function ownSession(lines: string, env: Record<string, string | undefined>): string {
  const sessions = lines.split("\n").filter(line => line !== "").map(line => fields(json(line, "ono ls"), "ono ls"));
  const conversations = [env.CLAUDE_CODE_SESSION_ID, env.CODEX_THREAD_ID].filter(one => one !== undefined && one !== "");
  const [named] = conversations;
  const block = env.REX_BLOCK;
  const found = sessions.filter(({ ended, harness, conversation, tab }) => ended !== true && (named !== undefined
    ? conversation === named
    : block !== undefined && block !== "" && !NAMING.has(harness) && typeof tab === "string" && tab.endsWith(`/${block}`)));
  const [session] = found;
  if (conversations.length > 1 || found.length !== 1 || typeof session?.id !== "string") {
    throw new Error("cannot tell which agent you are. Pass --agent with your ID, which agents_list has");
  }
  return session.id;
}

/** With its machine, as ono-worker has it. */
export async function ownAgent(ono: Agents, session: string): Promise<string> {
  for (const host of await ono.hosts()) {
    const agentId = `${host}:${session}`;
    if (await ono.isLive(agentId)) return agentId;
  }
  throw new Error(`ono-worker does not have your session ${session}`);
}
