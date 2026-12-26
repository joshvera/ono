// Tells the orchestrator of a project what is pending, in one message. specs/pr-bundles.spock has the rules.
//
// ono-worker takes one message under each request ID. So as long as it is not known whether a message was taken, whatever
// is sent next has the same ID: either it is the first to come, or ono-worker says that it has another one already.
import { bundle, LONGEST } from "#pr-watch/bundle";
import type { Config } from "#pr-watch/config";
import { settle } from "#pr-watch/diff";
import type { Notice, Settles } from "#pr-watch/diff";
import { Refused } from "#pr-watch/ono";
import type { Ono, Receipt } from "#pr-watch/ono";
import type { State } from "#pr-watch/state";

const HOUR = 3_600_000;
/** Many more than the history that is read has. */
const MOST_TOLD = 200;

/** What is written down about a notice while nobody knows whether it was delivered. */
export type Told = {
  id: string;
  event: string;
  /** Or "host-watch". */
  repo: string;
} & (
  | { about: "pull"; pr: number; headSha: string; settles: Settles }
  | { about: "branch"; headSha: string }
  /** As in the state. */
  | { about: "host-watch"; silence: number }
);
export type Pending = Notice & Told;

/** A message that may have been taken. */
export type Try = { text: string; notices: readonly Told[] };
/** The tries under one request ID, the last one at the end. */
export type Sending = { agentId: string; requestId: string; tries: readonly Try[] };

export type Entry = {
  at: string;
  /** Or "host-watch". */
  repo: string;
  /** Null for the default branch. */
  pr: number | null;
  /** Null for host-watch. */
  headSha: string | null;
  event: string;
  /** Of the notice. */
  notice: string;
  projectId: string;
  /** Of the message that it was in, with others or alone. Null if none was sent. */
  requestId: string | null;
  /** Null if nobody was asked. */
  orchestrator: string | null;
  result: Receipt | "vacant" | "capped" | "failed";
};

export type DeliverDeps = {
  ono: Pick<Ono, "orchestrator" | "prompt">;
  now(): number;
  /** Of letters, digits and _.:- only. */
  newId(): string;
  save(state: State): Promise<void>;
  /** For the wake log. */
  log(entry: Entry): Promise<void>;
};

const isTaken = (result: Entry["result"]): boolean => result === "delivered" || result === "duplicate" || result === "conflict";

const idsOf = (notices: readonly Told[]): string => notices.map(({ id }) => id).join(" ");

const toldOf = (one: Pending): Told => {
  const { id, event, repo } = one;
  switch (one.about) {
    case "pull": return { id, event, repo, about: one.about, pr: one.pr, headSha: one.headSha, settles: one.settles };
    case "branch": return { id, event, repo, about: one.about, headSha: one.headSha };
    case "host-watch": return { id, event, repo, about: one.about, silence: one.silence };
  }
};

export function remember(state: State, repo: string, shas: readonly string[]): void {
  state.told.set(repo, [...state.told.get(repo) ?? [], ...shas].slice(-MOST_TOLD));
}

/** Writes down that it was told. The configuration and GitHub can have changed since it was sent. */
function settleIn(state: State, told: Told): void {
  switch (told.about) {
    case "pull": {
      const prs = state.repos.get(told.repo)?.prs;
      const snapshot = prs?.get(told.pr);
      if (snapshot !== undefined) prs?.set(told.pr, settle(snapshot, [told]));
      return;
    }
    case "branch":
      // Without a baseline there is nothing to add to: it would be taken for one.
      if (state.told.get(told.repo)?.includes(told.headSha) === false) remember(state, told.repo, [told.headSha]);
      return;
    case "host-watch":
      state.silence = told.silence;
  }
}

/** `tries`: how many different messages are tried under one ID. After that the last is repeated, so that the state file stays small. */
export function deliverer(
  { maxWakesPerHour }: Pick<Config, "maxWakesPerHour">, state: State, deps: DeliverDeps, { longest = LONGEST, tries: most = 10 } = {},
) {
  /** What did not go out is tried at every poll, and logged once. */
  const logged = new Set<string>();

  /** Sends one message at most. False if it did not work. What is not settled is still pending at the next poll. */
  return async function deliver(projectId: string, pending: readonly Pending[], trouble: (error: unknown) => void): Promise<boolean> {
    if (pending.length === 0) return true;
    let orchestrator: string | null = null;
    let requestId: string | null = null;
    const log = async (notices: readonly Told[], result: Entry["result"]) => {
      for (const { id, repo, event, ...one } of notices) {
        const key = `${id} ${result}`;
        if (!isTaken(result) && logged.has(key)) continue;
        logged.add(key);
        await deps.log({
          at: new Date(deps.now()).toISOString(), repo, pr: one.about === "pull" ? one.pr : null,
          headSha: one.about === "host-watch" ? null : one.headSha, event, notice: id, projectId, requestId, orchestrator, result,
        });
      }
    };

    const recent = (state.wakes.get(projectId) ?? []).filter(at => deps.now() - at < HOUR);
    if (recent.length >= maxWakesPerHour) {
      await log(pending, "capped");
      return true;
    }
    try {
      orchestrator = await deps.ono.orchestrator(projectId);
    } catch (error) {
      trouble(error);
      await log(pending, "failed");
      return false;
    }
    if (orchestrator === null) {
      await log(pending, "vacant");
      return true;
    }

    const before = state.sending.get(projectId);
    // Another agent has nothing under this ID, and hears everything that is still pending.
    const open = before?.agentId === orchestrator ? before : { agentId: orchestrator, requestId: `pr-watch:bundle:${deps.newId()}`, tries: [] };
    requestId = open.requestId;
    const { text, told } = bundle(pending, longest);
    // The same notices are the same message, also if a count in them has changed.
    const again = open.tries.find(one => idsOf(one.notices) === idsOf(told)) ?? (open.tries.length >= most ? open.tries.at(-1) : undefined);
    const sent: Try = again ?? { text, notices: told.map(toldOf) };
    if (again === undefined) {
      state.sending.set(projectId, { ...open, tries: [...open.tries, sent] });
      // Before it is sent. Otherwise a crash right after that would leave no trace of it.
      await deps.save(state);
    }

    let receipt: Receipt;
    let had: Try | undefined = sent;
    try {
      receipt = await deps.ono.prompt(orchestrator, requestId, sent.text);
      if (receipt === "conflict") had = await taken(orchestrator, requestId, open.tries);
    } catch (error) {
      if (again === undefined && error instanceof Refused && !error.isInDoubt) {
        state.sending.set(projectId, open);
        await deps.save(state);
      }
      trouble(error);
      await log(sent.notices, "failed");
      return false;
    }
    // If it is none of them, state.json is not the one that this ID is from. Then all is told under a new ID: rather twice than never.
    const notices = had?.notices ?? [];
    for (const one of notices) settleIn(state, one);
    state.sending.delete(projectId);
    state.wakes.set(projectId, [...recent, deps.now()]);
    await deps.save(state);
    await log(notices, receipt);
    return true;
  };

  /** Which one ono-worker has under this ID. It takes no other any more, so to send each again is no second prompt. */
  async function taken(agentId: string, requestId: string, tries: readonly Try[]): Promise<Try | undefined> {
    for (const one of tries) if (await deps.ono.prompt(agentId, requestId, one.text) !== "conflict") return one;
    return undefined;
  }
}
