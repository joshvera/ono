// Tells the orchestrator of a project what is pending, in one message. specs/pr-bundles.spock has the rules.
//
// ono-worker takes one message under each request ID. So as long as it is not known whether a message was taken, whatever
// is sent next has the same ID: either it is the first to come, or ono-worker says that it has another one already.
import { bundle, LONGEST } from "#pr-watch/bundle";
import type { Config } from "#pr-watch/config";
import { settle } from "#pr-watch/diff";
import type { Notice, Settles, Snapshot } from "#pr-watch/diff";
import { Refused } from "#pr-watch/ono";
import type { Ono, Receipt } from "#pr-watch/ono";
import type { State } from "#pr-watch/state";

const HOUR = 3_600_000;
/** Many more than the history that is read has. */
const MOST_TOLD = 200;

type OfPull = { about: "pull"; pr: number; headSha: string };
type OfBranch = { about: "branch"; headSha: string };
type OfHostWatch = { about: "host-watch" };
/** What is written down about a notice while nobody knows whether it was delivered. */
export type Told = {
  id: string;
  event: string;
  /** Or "host-watch". */
  repo: string;
} & (OfPull | OfBranch | OfHostWatch);
export type Pending = Notice & { repo: string } & (
  | OfPull & { settles: Settles }
  | OfBranch
  /** As in the state. */
  | OfHostWatch & { silence: number }
);

/**
 * What the state is to say about the pull requests and the host-watch in a message, if it turns out that it was taken. Every look brings this up
 * to date as it does the state itself. So a late answer finds what it would have led to if it had come at once, whatever has changed since.
 */
export type IfTaken = {
  /** By repository. */
  prs: Map<string, Map<number, Snapshot>>;
  /** Null if there is nothing to say about it, or not any more. */
  silence: number | null;
};
/** A message that may have been taken. */
export type Try = { text: string; notices: readonly Told[]; ifTaken: IfTaken };
/** The tries under one request ID, the last one at the end. */
export type Sending = { agentId: string; requestId: string; tries: readonly Try[] };

/** What a look has found for a project. */
export type News = {
  /** What is news as far as the state says. */
  pending: Pending[];
  /** By try, what is news if that one was taken. For example that checks pass, if it said that they failed. */
  ifTaken: Map<Try, Pending[]>;
};
export const noNews = (): News => ({ pending: [], ifTaken: new Map() });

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

/**
 * ono-worker tells messages apart by their words alone. What is new in the words of an earlier try, such as a comment in place of a deleted one,
 * would be taken for that one.
 */
const apart = (text: string, tries: readonly Try[]): string => {
  const same = tries.filter(one => one.text.startsWith(text)).length;
  return same === 0 ? text : `${text} (News ${same + 1} in these words.)`;
};

const idsOf = (notices: readonly Told[]): string => notices.map(({ id }) => id).join(" ");

const toldOf = (one: Pending): Told => {
  const { id, event, repo } = one;
  switch (one.about) {
    case "pull": return { id, event, repo, about: one.about, pr: one.pr, headSha: one.headSha };
    case "branch": return { id, event, repo, about: one.about, headSha: one.headSha };
    case "host-watch": return { id, event, repo, about: one.about };
  }
};

export function remember(state: State, repo: string, shas: readonly string[]): void {
  state.told.set(repo, [...state.told.get(repo) ?? [], ...shas].slice(-MOST_TOLD));
}

/** `notices` are from the look that the state is from. */
function foresee(state: State, notices: readonly Pending[]): IfTaken {
  const ifTaken: IfTaken = { prs: new Map(), silence: null };
  for (const one of notices) {
    if (one.about === "host-watch") ifTaken.silence = one.silence;
    if (one.about !== "pull") continue;
    const prs = ifTaken.prs.get(one.repo) ?? new Map<number, Snapshot>();
    const snapshot = prs.get(one.pr) ?? state.repos.get(one.repo)?.prs.get(one.pr);
    if (snapshot !== undefined) ifTaken.prs.set(one.repo, prs.set(one.pr, settle(snapshot, [one])));
  }
  return ifTaken;
}

/** Writes down that it was taken, however long ago. */
function settleIn(state: State, { notices, ifTaken: { prs, silence } }: Try): void {
  for (const [repo, snapshots] of prs) for (const [number, snapshot] of snapshots) state.repos.get(repo)?.prs.set(number, snapshot);
  if (silence !== null) state.silence = silence;
  for (const one of notices) {
    // Without a baseline there is nothing to add to: it would be taken for one.
    if (one.about === "branch" && state.told.get(one.repo)?.includes(one.headSha) === false) remember(state, one.repo, [one.headSha]);
  }
}

/** `tries`: how many different messages are tried under one ID. After that the last is repeated, so that the state file stays small. */
export function deliverer(
  { maxWakesPerHour }: Pick<Config, "maxWakesPerHour">, state: State, deps: DeliverDeps, { longest = LONGEST, tries: most = 10 } = {},
) {
  /** What did not go out is tried at every poll, and logged once. */
  const logged = new Set<string>();

  /** Sends one message at most. False if it did not work. What is not settled is still pending at the next poll. */
  return async function deliver(projectId: string, { pending, ifTaken }: News, trouble: (error: unknown) => void): Promise<boolean> {
    if (pending.length === 0 && ifTaken.size === 0) return true;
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
    // If something is news only if one of the tries was taken, it is sent to find out. Without that, nobody might ever hear of it.
    const news = pending.length > 0 ? pending : open.tries.map(one => ifTaken.get(one) ?? []).find(({ length }) => length > 0) ?? [];
    if (news.length === 0) return true;
    requestId = open.requestId;
    const { text, told } = bundle(news, longest);
    // The same notices are the same message, also if a count in them has changed.
    const again = open.tries.find(one => idsOf(one.notices) === idsOf(told)) ?? (open.tries.length >= most ? open.tries.at(-1) : undefined);
    const sent: Try = again ?? { text: apart(text, open.tries), notices: told.map(toldOf), ifTaken: foresee(state, told) };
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
    if (had !== undefined) settleIn(state, had);
    state.sending.delete(projectId);
    state.wakes.set(projectId, [...recent, deps.now()]);
    await deps.save(state);
    await log(had?.notices ?? [], receipt);
    return true;
  };

  /** Which one ono-worker has under this ID. It takes no other any more, so to send each again is no second prompt. */
  async function taken(agentId: string, requestId: string, tries: readonly Try[]): Promise<Try | undefined> {
    for (const one of tries) if (await deps.ono.prompt(agentId, requestId, one.text) !== "conflict") return one;
    return undefined;
  }
}
