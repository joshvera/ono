// Tells the orchestrator of a project what is pending, in one message. specs/pr-bundles.spock has the rules.
//
// What state.json says was told is what the orchestrators heard, in that order, but for one message of each project: the one in `sending`. A
// message is written down as told, and as owed, before it is sent. Until ono-worker is known to have it, every poll sends it again, word for
// word and under its ID, and nothing else. ono-worker takes one message under each ID, so it is taken once, nothing overtakes it, and no
// answer settles anything late: whenever one comes, what it says is written down already.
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

type OfPull = { about: "pull"; pr: number; headSha: string };
type OfBranch = { about: "branch"; headSha: string };
type OfHostWatch = { about: "host-watch" };
/** What the log says about a notice. */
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

/** A message that is written down as told, and that ono-worker may not have yet. It goes out as it is until it does. */
export type Owed = { requestId: string; text: string; notices: readonly Told[] };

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

/**
 * Writes down that the notices were told. They are from the look that the state is from, so nothing is settled onto a state that has moved on.
 * Returns how to take it back, which is right only until the next look.
 */
function settleIn(state: State, notices: readonly Pending[]): () => void {
  const back: (() => void)[] = [];
  for (const one of notices) {
    switch (one.about) {
      case "pull": {
        const prs = state.repos.get(one.repo)?.prs;
        const snapshot = prs?.get(one.pr);
        if (prs === undefined || snapshot === undefined) break;
        prs.set(one.pr, settle(snapshot, [one]));
        back.push(() => prs.set(one.pr, snapshot));
        break;
      }
      case "branch": {
        const told = state.told.get(one.repo);
        // Without a baseline there is nothing to add to: it would be taken for one.
        if (told === undefined) break;
        remember(state, one.repo, [one.headSha]);
        back.push(() => state.told.set(one.repo, told));
        break;
      }
      case "host-watch": {
        const { silence } = state;
        state.silence = one.silence;
        back.push(() => { state.silence = silence; });
        break;
      }
    }
  }
  return () => { for (const undo of back.reverse()) undo(); };
}

export function deliverer({ maxWakesPerHour }: Pick<Config, "maxWakesPerHour">, state: State, deps: DeliverDeps, { longest = LONGEST } = {}) {
  /** What did not go out is tried at every poll, and logged once. */
  const logged = new Set<string>();
  const newRequestId = () => `pr-watch:bundle:${deps.newId()}`;

  /** Sends one message at most: the one that is owed, or else what is pending. False if it did not work. What is not told is still pending at the next poll. */
  return async function deliver(projectId: string, pending: readonly Pending[], trouble: (error: unknown) => void): Promise<boolean> {
    const owed = state.sending.get(projectId);
    if (owed === undefined && pending.length === 0) return true;
    let orchestrator: string | null = null;
    let requestId = owed?.requestId ?? null;
    const log = async (notices: readonly Told[], result: Entry["result"]) => {
      for (const { id, repo, event, ...one } of notices) {
        const key = `${id} ${result}`;
        if (result !== "delivered" && result !== "duplicate" && logged.has(key)) continue;
        logged.add(key);
        await deps.log({
          at: new Date(deps.now()).toISOString(), repo, pr: one.about === "pull" ? one.pr : null,
          headSha: one.about === "host-watch" ? null : one.headSha, event, notice: id, projectId, requestId, orchestrator, result,
        });
      }
    };
    /** What goes out next. */
    const waiting = owed?.notices ?? pending;

    const recent = (state.wakes.get(projectId) ?? []).filter(at => deps.now() - at < HOUR);
    if (recent.length >= maxWakesPerHour) {
      await log(waiting, "capped");
      return true;
    }
    try {
      orchestrator = await deps.ono.orchestrator(projectId);
    } catch (error) {
      trouble(error);
      await log(waiting, "failed");
      return false;
    }
    if (orchestrator === null) {
      await log(waiting, "vacant");
      return true;
    }

    let message = owed;
    let takeBack: (() => void) | null = null;
    if (message === undefined) {
      const { text, told } = bundle(pending, longest);
      message = { requestId: newRequestId(), text, notices: told.map(toldOf) };
      takeBack = settleIn(state, told);
      state.sending.set(projectId, message);
      // Before it is sent. Otherwise a crash right after that would leave no trace of it.
      await deps.save(state);
    }
    ({ requestId } = message);

    let receipt: Receipt;
    try {
      receipt = await deps.ono.prompt(orchestrator, message.requestId, message.text);
    } catch (error) {
      // ono-worker is certain that it took nothing, and nothing was looked at since this was written down. So it is as if it had not been sent,
      // and the next look tells how things are by then. Anything else leaves the message owed.
      const isCertain = error instanceof Refused && !error.isInDoubt;
      if (takeBack !== null && isCertain) {
        takeBack();
        state.sending.delete(projectId);
        await deps.save(state);
      }
      trouble(error);
      await log(message.notices, "failed");
      return false;
    }
    if (receipt === "conflict") {
      // It has other words under this ID, so state.json is not the one that the ID is from. Rather twice than never.
      state.sending.set(projectId, { ...message, requestId: newRequestId() });
      await deps.save(state);
      trouble(new Error("ono-worker has another message under the ID of this one, which is sent again under a new ID"));
      await log(message.notices, "failed");
      return false;
    }
    state.sending.delete(projectId);
    state.wakes.set(projectId, [...recent, deps.now()]);
    await deps.save(state);
    await log(message.notices, receipt);
    return true;
  };
}
