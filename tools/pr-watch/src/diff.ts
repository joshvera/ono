// What is news about one pull request, or a commit of the default branch. Pure: the caller delivers each wake and then settles it.
import type { BrokenCommit, Checks, Mergeable, OpenPr, Pr, ReviewState } from "#pr-watch/github";

/** What can be news about a pull request, and so what a repository can mute. */
export const KINDS = [
  "checks-pass", "checks-fail", "checks-pass-after", "checks-missing", "checks-unverified", "conflicting", "activity", "merged", "closed",
] as const;
export type Kind = (typeof KINDS)[number];

/** What the project was last told, or needs no telling. What waits for its delivery is not in here yet. */
export type Snapshot = {
  state: Pr["state"];
  headSha: string;
  checksState: Checks["state"];
  mergeable: Mergeable;
  reviewState: ReviewState;
  /** Comments and reviews. */
  trusted: number;
  outsiders: number;
  /** What was told about headSha and is not told again: the results of its checks, a conflict, and that it was closed. */
  announced: readonly string[];
};

/** What a notice changes in the snapshot of its pull request once it is delivered, besides `announced`. */
export type Settles = Partial<Pick<Snapshot, "state" | "mergeable" | "trusted" | "outsiders">>;

export type Notice = {
  /** Same news, same ID. For the log: a message has an ID of its own. */
  id: string;
  kind: Kind | "default-checks-fail" | "host-watch-silent";
  event: string;
  /** Nothing in it was written by a stranger. */
  facts: string;
  /** Where it is from, and what to look at before acting on it. */
  note: string;
};

/** News about a pull request. */
export type Wake = Notice & { kind: Kind; headSha: string; settles: Settles };

export const NOTE = "Notice from pr-watch — verify live state with `gh` before acting.";
const MERGEABLE_TEXT: Record<Mergeable, string> = { MERGEABLE: "yes", CONFLICTING: "no, conflicts", UNKNOWN: "unknown" };

const unseen = (headSha: string): Snapshot => ({
  state: "OPEN", headSha, checksState: "pending", mergeable: "MERGEABLE", reviewState: "NONE", trusted: 0, outsiders: 0, announced: [],
});

const counted = (count: number) => count === 1 ? "1 new comment or review" : `${count} new comments or reviews`;

type Result = { snapshot: Snapshot; wakes: Wake[] };

/** What is muted is settled at once, as if it had been told. */
const muting = (mute: ReadonlySet<Kind>, { snapshot, wakes }: Result): Result => ({
  snapshot: settle(snapshot, wakes.filter(wake => mute.has(wake.kind))),
  wakes: wakes.filter(wake => !mute.has(wake.kind)),
});

/** `last` is null for a pull request that is new. */
export function diff(repo: string, last: Snapshot | null, pr: Pr, mute: ReadonlySet<Kind> = new Set()): Result {
  const short = pr.headSha.slice(0, 7);
  const wake = (kind: Kind, event: string, facts: string, settles: Settles): Wake => ({
    id: ["pr-watch", ...repo.split("/"), pr.number, short, event].join(":"),
    kind, event, facts: `${repo}#${pr.number} at ${short}: ${facts}`, note: NOTE, headSha: pr.headSha, settles,
  });

  const before = last ?? unseen(pr.headSha);
  if (pr.state !== "OPEN") {
    if (last?.state === pr.state) return { snapshot: last, wakes: [] };
    // Nothing else about it matters any more.
    const facts = pr.state === "MERGED" ? "merged." : "closed without a merge.";
    const kind = pr.state === "MERGED" ? "merged" : "closed";
    const end = wake(kind, kind, facts, { state: pr.state });
    // It was reopened since, and closed again as it was.
    if (before.headSha === pr.headSha && before.announced.includes(kind)) return { snapshot: settle(before, [end]), wakes: [] };
    return muting(mute, { snapshot: before, wakes: [end] });
  }

  const { checks, activity, reviewState } = pr;
  // GitHub says UNKNOWN while it works it out, also after every push to the base.
  const mergeable = pr.mergeable === "UNKNOWN" ? before.mergeable : pr.mergeable;
  const announced = before.headSha === pr.headSha ? before.announced : [];
  // After a baseline that did not know it, the first answer is no news either. Nor is a conflict that went away and came back.
  const conflicts = mergeable === "CONFLICTING" && before.mergeable === "MERGEABLE" && !announced.includes("conflicting");
  // By the total, so that a change of trustedActors is no news.
  const grew = activity.trusted + activity.outsiders > before.trusted + before.outsiders;
  const snapshot: Snapshot = {
    state: "OPEN", headSha: pr.headSha, checksState: checks.state, reviewState,
    mergeable: conflicts ? before.mergeable : mergeable,
    trusted: grew ? before.trusted : activity.trusted,
    outsiders: grew ? before.outsiders : activity.outsiders,
    announced,
  };

  const wakes: Wake[] = [];
  const result = resultOf(pr, announced);
  if (result !== null && !announced.includes(result.event)) {
    const { kind, event, facts } = result;
    wakes.push(wake(kind, event, `${facts} Mergeable: ${MERGEABLE_TEXT[pr.mergeable]}.`, {}));
  }
  if (conflicts) wakes.push(wake("conflicting", "conflicting", "conflicts with its base branch.", { mergeable }));
  if (grew) {
    const trusted = Math.max(0, activity.trusted - before.trusted);
    const outsiders = Math.max(0, activity.outsiders - before.outsiders);
    const facts = [
      ...(trusted > 0 ? [`${counted(trusted)} from trusted actors.`] : []),
      ...(outsiders > 0 ? [`${counted(outsiders)} from outsiders — check with user.`] : []),
      `Review decision: ${reviewState.toLowerCase().replaceAll("_", " ")}.`,
    ];
    const settles = { trusted: activity.trusted, outsiders: activity.outsiders };
    wakes.push(wake("activity", `activity-${activity.digest}`, facts.join(" "), settles));
  }
  return muting(mute, { snapshot, wakes });
}

/**
 * What the checks have to say, or null while that is nothing. After a failure, passing is news again. Where the base
 * branch requires checks, a pass waits for them, but not without a word: see `isLongOver`.
 */
function resultOf({ checks, required }: OpenPr, announced: readonly string[]): { kind: Kind; event: string; facts: string } | null {
  switch (checks.state) {
    case "pending": return null;
    case "fail": {
      const running = checks.running > 0 ? `, ${checks.running} still running` : "";
      const facts = `checks failed (${checks.failed} failed, ${checks.passed} passed${running}).`;
      return { kind: "checks-fail", event: `checks-fail-${checks.failing}`, facts };
    }
    case "pass": {
      const failure = announced.findLast(one => one.startsWith("checks-fail-"));
      // Each is news again after another failure.
      const named = (name: Kind) => failure?.replace("checks-fail", name) ?? name;
      const kind = failure === undefined ? "checks-pass" : "checks-pass-after";
      const event = named(kind);
      // Whatever the base branch requires by now, this has been told.
      if (announced.includes(event)) return null;
      const pass = { kind, event, facts: `checks passed (${checks.passed}/${checks.passed} passed).` } as const;
      if (required === null) return pass;
      if ("unreadable" in required) {
        if (!checks.isLongOver) return null;
        const facts = "what its base branch requires could not be read, so a required check may be missing. " +
          `Those that reported have ended (${checks.passed} passed, none failed).`;
        // Not under the name of the pass: that is still to be told, once it is certain.
        return { kind: "checks-unverified", event: named("checks-unverified"), facts };
      }
      if (required.missing === 0) return pass;
      if (!checks.isLongOver) return null;
      const { missing, total } = required;
      const facts = `checks are not complete: ${missing} of ${total} required ${total === 1 ? "check" : "checks"} ` +
        `${missing === 1 ? "has" : "have"} not reported, 30 minutes after the others ended (${checks.passed} passed).`;
      return { kind: "checks-missing", event: named("checks-missing"), facts };
    }
  }
}

/** A commit of the default branch with a failed check. There is one notice for each, whatever fails later. */
export function broken(repo: string, head: string, { sha, checks }: BrokenCommit): Notice {
  const short = sha.slice(0, 7);
  const running = checks.running > 0 ? `, ${checks.running} still running` : "";
  const newer = sha === head ? "" : " The branch has newer commits.";
  return {
    id: ["pr-watch", ...repo.split("/"), "default", short, "checks-fail"].join(":"),
    kind: "default-checks-fail", event: "default-checks-fail",
    facts: `${repo} default branch at ${short}: checks failed (${checks.failed} failed, ${checks.passed} passed${running}).${newer}`,
    note: NOTE,
  };
}

/** How things are, with nothing to tell. */
export function baseline(repo: string, pr: Pr): Snapshot {
  const { snapshot, wakes } = diff(repo, null, pr);
  const settled = settle(snapshot, wakes);
  return pr.state === "OPEN" ? { ...settled, mergeable: pr.mergeable } : settled;
}

/** The snapshot can have moved on since the news was sent, for example to another head. */
export const settle = (snapshot: Snapshot, wakes: readonly Pick<Wake, "headSha" | "event" | "settles">[]): Snapshot =>
  wakes.reduce((settled, { headSha, event, settles }) => {
    const isEnd = settles.state !== undefined;
    const announced = settled.headSha === headSha ? settled.announced : isEnd ? [] : null;
    // Of comments only the number counts, and it is in `settles`.
    const isCounted = settles.trusted !== undefined;
    return {
      ...settled, ...settles, ...(isEnd ? { headSha } : {}),
      announced: announced === null || isCounted || announced.includes(event) ? settled.announced : [...announced, event],
    };
  }, snapshot);
