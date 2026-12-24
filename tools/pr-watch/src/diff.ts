// What is news about one pull request, or a commit of the default branch. Pure: the caller delivers each wake and then settles it.
import type { BrokenCommit, Checks, Mergeable, Pr, ReviewState } from "#pr-watch/github";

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
  /** The results of checks that were told for headSha. */
  announced: readonly string[];
};

export type Notice = {
  /** Same news, same ID, so a retry is not a second prompt. */
  requestId: string;
  event: string;
  text: string;
};

export type Wake = Notice & {
  /** To be merged into the snapshot once it is delivered. */
  settles: Partial<Snapshot>;
};

const NOTE = "Notice from pr-watch — verify live state with `gh` before acting.";
const MERGEABLE_TEXT: Record<Mergeable, string> = { MERGEABLE: "yes", CONFLICTING: "no, conflicts", UNKNOWN: "unknown" };

const unseen = (headSha: string): Snapshot => ({
  state: "OPEN", headSha, checksState: "pending", mergeable: "MERGEABLE", reviewState: "NONE", trusted: 0, outsiders: 0, announced: [],
});

const counted = (count: number) => count === 1 ? "1 new comment or review" : `${count} new comments or reviews`;

/** `last` is null for a pull request that is new. */
export function diff(repo: string, last: Snapshot | null, pr: Pr): { snapshot: Snapshot; wakes: Wake[] } {
  const short = pr.headSha.slice(0, 7);
  const wake = (event: string, facts: string, settles: Wake["settles"]): Wake => ({
    // ono-worker takes letters, digits and _.:- only, so no "/" or "#".
    requestId: ["pr-watch", ...repo.split("/"), pr.number, short, event].join(":"),
    event, text: `${repo}#${pr.number} at ${short}: ${facts} ${NOTE}`, settles,
  });

  const before = last ?? unseen(pr.headSha);
  if (pr.state !== "OPEN") {
    if (last?.state === pr.state) return { snapshot: last, wakes: [] };
    // Nothing else about it matters any more.
    const facts = pr.state === "MERGED" ? "merged." : "closed without a merge.";
    return { snapshot: before, wakes: [wake(pr.state.toLowerCase(), facts, { state: pr.state, headSha: pr.headSha })] };
  }

  const { checks, activity, reviewState } = pr;
  // GitHub says UNKNOWN while it works it out, also after every push to the base.
  const mergeable = pr.mergeable === "UNKNOWN" ? before.mergeable : pr.mergeable;
  // After a baseline that did not know it, the first answer is no news either.
  const conflicts = mergeable === "CONFLICTING" && before.mergeable === "MERGEABLE";
  // By the total, so that a change of trustedActors is no news.
  const grew = activity.trusted + activity.outsiders > before.trusted + before.outsiders;
  const snapshot: Snapshot = {
    state: "OPEN", headSha: pr.headSha, checksState: checks.state, reviewState,
    mergeable: conflicts ? before.mergeable : mergeable,
    trusted: grew ? before.trusted : activity.trusted,
    outsiders: grew ? before.outsiders : activity.outsiders,
    announced: before.headSha === pr.headSha ? before.announced : [],
  };

  const wakes: Wake[] = [];
  const result = resultOf(checks, snapshot.announced);
  if (result !== null && !snapshot.announced.includes(result)) {
    const running = checks.running > 0 ? `, ${checks.running} still running` : "";
    const facts = checks.state === "pass"
      ? `checks passed (${checks.passed}/${checks.passed} passed).`
      : `checks failed (${checks.failed} failed, ${checks.passed} passed${running}).`;
    wakes.push(wake(result, `${facts} Mergeable: ${MERGEABLE_TEXT[pr.mergeable]}.`, { announced: [...snapshot.announced, result] }));
  }
  if (conflicts) wakes.push(wake("conflicting", "conflicts with its base branch.", { mergeable }));
  if (grew) {
    const trusted = Math.max(0, activity.trusted - before.trusted);
    const outsiders = Math.max(0, activity.outsiders - before.outsiders);
    const facts = [
      ...(trusted > 0 ? [`${counted(trusted)} from trusted actors.`] : []),
      ...(outsiders > 0 ? [`${counted(outsiders)} from outsiders — check with user.`] : []),
      `Review decision: ${reviewState.toLowerCase().replaceAll("_", " ")}.`,
    ];
    wakes.push(wake(`activity-${activity.digest}`, facts.join(" "), { trusted: activity.trusted, outsiders: activity.outsiders }));
  }
  return { snapshot, wakes };
}

/** A name for the result of the checks, or null while there is none. After a failure, passing is news again. */
function resultOf(checks: Checks, announced: readonly string[]): string | null {
  switch (checks.state) {
    case "pending": return null;
    case "fail": return `checks-fail-${checks.failing}`;
    case "pass": {
      const failure = announced.findLast(one => one.startsWith("checks-fail-"));
      return failure === undefined ? "checks-pass" : failure.replace("checks-fail-", "checks-pass-after-");
    }
  }
}

/** A commit of the default branch with a failed check. There is one notice for each, whatever fails later. */
export function broken(repo: string, head: string, { sha, checks }: BrokenCommit): Notice {
  const short = sha.slice(0, 7);
  const running = checks.running > 0 ? `, ${checks.running} still running` : "";
  const newer = sha === head ? "" : " The branch has newer commits.";
  return {
    requestId: ["pr-watch", ...repo.split("/"), "default", short, "checks-fail"].join(":"),
    event: "default-checks-fail",
    text: `${repo} default branch at ${short}: checks failed (${checks.failed} failed, ${checks.passed} passed${running}).${newer} ${NOTE}`,
  };
}

/** How things are, with nothing to tell. */
export function baseline(repo: string, pr: Pr): Snapshot {
  const { snapshot, wakes } = diff(repo, null, pr);
  const settled = settle(snapshot, wakes);
  return pr.state === "OPEN" ? { ...settled, mergeable: pr.mergeable } : settled;
}

export const settle = (snapshot: Snapshot, wakes: readonly Wake[]): Snapshot =>
  wakes.reduce((settled, wake) => ({ ...settled, ...wake.settles }), snapshot);
