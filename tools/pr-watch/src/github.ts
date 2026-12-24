// What GitHub says about the pull requests of one repository, through `gh` and its sign-in. Names, titles and texts
// that a stranger can choose end here: what leaves this file is numbers, fixed words, SHAs and hashes.
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { fields, integer, json, list, matching, oneOf, text, time } from "#pr-watch/parse";
import type { Parse } from "#pr-watch/parse";

export const MERGEABLE = ["MERGEABLE", "CONFLICTING", "UNKNOWN"] as const;
export const REVIEW_STATES = ["APPROVED", "CHANGES_REQUESTED", "REVIEW_REQUIRED", "NONE"] as const;
export type Mergeable = (typeof MERGEABLE)[number];
export type ReviewState = (typeof REVIEW_STATES)[number];

export type Checks = {
  state: "pending" | "pass" | "fail";
  passed: number; failed: number; running: number;
  /** Stands for the set of checks that failed. */
  failing: string;
};
/** Comments and reviews, by who wrote them. */
export type Activity = { trusted: number; outsiders: number; /** Stands for all of them. */ digest: string };

type Common = { number: number; headSha: string; createdAt: number };
export type OpenPr = Common & {
  state: "OPEN"; checks: Checks; mergeable: Mergeable; reviewState: ReviewState; activity: Activity;
};
export type EndedPr = Common & { state: "MERGED" | "CLOSED" };
export type Pr = OpenPr | EndedPr;

/** Runs `gh` and returns what it printed. */
export type Gh = (args: readonly string[]) => Promise<string>;

export const gh: Gh = args => new Promise((resolve, reject) => {
  execFile("gh", args, { maxBuffer: 64 * 1024 * 1024, timeout: 60_000 }, (error, stdout, stderr) => {
    if (error === null) return resolve(stdout);
    reject(new Error(`gh failed (${error.code ?? "stopped"}): ${stderr.trim().split("\n")[0] ?? ""}`));
  });
});

const digest = (parts: readonly string[]): string =>
  createHash("sha256").update(JSON.stringify([...parts].sort())).digest("hex").slice(0, 8);

type Verdict = "passed" | "skipped" | "failed" | "running";
const VERDICTS: ReadonlyMap<unknown, Verdict> = new Map<unknown, Verdict>([
  ["SUCCESS", "passed"], ["SKIPPED", "skipped"], ["NEUTRAL", "skipped"],
  ...["FAILURE", "ERROR", "CANCELLED", "TIMED_OUT", "ACTION_REQUIRED", "STARTUP_FAILURE"].map(one => [one, "failed"] as const),
]);

type Check = { name: string; verdict: Verdict; startedAt: number; completedAt: number };

const check: Parse<Check> = (value, at) => {
  const one = fields(value, at);
  const isRun = oneOf("CheckRun", "StatusContext")(one.__typename, `${at}.__typename`) === "CheckRun";
  const when = (key: string) => typeof one[key] === "string" && one[key] !== "" ? time(one[key], `${at}.${key}`) : 0;
  return {
    name: JSON.stringify(isRun ? [one.workflowName, one.name] : [one.context]),
    // Whatever is not known here, such as a new word of GitHub's, does not count as finished.
    verdict: (isRun && one.status !== "COMPLETED" ? undefined : VERDICTS.get(isRun ? one.conclusion : one.state)) ?? "running",
    startedAt: when("startedAt"),
    completedAt: when(isRun ? "completedAt" : "startedAt"),
  };
};

/** A job that waits for others has no check yet when the last of them ends. All green has to last this long. */
const QUIET_MS = 30_000;

export function summarize(rollup: unknown, at: string, now: number): Checks {
  // Of two runs with one name, the later one counts. `gh pr checks` also tells apart what started them, but its JSON for a list does not say.
  const latest = new Map<string, Check>();
  for (const one of list(check)(rollup, at)) {
    const other = latest.get(one.name);
    if (other === undefined || one.startedAt >= other.startedAt) latest.set(one.name, one);
  }
  const checks = [...latest.values()];
  const count = (verdict: Verdict) => checks.filter(one => one.verdict === verdict).length;
  const [passed, failed, running] = [count("passed"), count("failed"), count("running")];
  const isQuiet = checks.every(one => now - one.completedAt >= QUIET_MS);
  return {
    // Without any check that passed there is nothing to call green: they may not have started.
    state: failed > 0 ? "fail" : passed > 0 && running === 0 && isQuiet ? "pass" : "pending",
    passed, failed, running,
    failing: digest(checks.filter(one => one.verdict === "failed").map(one => one.name)),
  };
}

function summarizeActivity(comments: unknown, reviews: unknown, at: string, trustedActors: ReadonlySet<string>): Activity {
  const entry: Parse<{ id: string; isTrusted: boolean; isDraft: boolean }> = (value, where) => {
    const one = fields(value, where);
    // A deleted account has no login. It is an outsider.
    const login = one.author === null ? "" : fields(one.author, `${where}.author`).login;
    return {
      id: text(one.id, `${where}.id`),
      isTrusted: typeof login === "string" && trustedActors.has(login.toLowerCase()),
      // Not submitted yet. Only its own author sees it.
      isDraft: one.state === "PENDING",
    };
  };
  const all = [...list(entry)(comments, `${at}.comments`), ...list(entry)(reviews, `${at}.reviews`)].filter(one => !one.isDraft);
  const trusted = all.filter(one => one.isTrusted).length;
  return { trusted, outsiders: all.length - trusted, digest: digest(all.map(one => one.id)) };
}

const COMMON = ["number", "state", "headRefOid", "createdAt"];
const OPEN = [...COMMON, "mergeable", "reviewDecision", "comments", "reviews", "statusCheckRollup"];
const MOST_OPEN = 200;
const RECENTLY_ENDED = 30;
/** `gh pr list` cuts the checks, comments and reviews of each pull request here. `gh pr view` has all. */
const LONGEST_LIST = 100;

const common = (value: Record<string, unknown>, at: string): Common => ({
  number: integer(1)(value.number, `${at}.number`),
  headSha: matching(/^[0-9a-f]{40,64}$/)(value.headRefOid, `${at}.headRefOid`),
  createdAt: time(value.createdAt, `${at}.createdAt`),
});

const ended: Parse<EndedPr | null> = (value, at) => {
  const one = fields(value, at);
  const state = oneOf("OPEN", "MERGED", "CLOSED")(one.state, `${at}.state`);
  // It was reopened between two calls. The next poll has it among the open ones.
  return state === "OPEN" ? null : { ...common(one, at), state };
};

type Query = { repo: string; trustedActors: ReadonlySet<string>; now: number };

const open = ({ trustedActors, now }: Query): Parse<OpenPr> => (value, at) => {
  const one = fields(value, at);
  return {
    ...common(one, at), state: "OPEN",
    checks: summarize(one.statusCheckRollup ?? [], `${at}.statusCheckRollup`, now),
    mergeable: oneOf(...MERGEABLE)(one.mergeable, `${at}.mergeable`),
    reviewState: oneOf(...REVIEW_STATES)(one.reviewDecision || "NONE", `${at}.reviewDecision`),
    activity: summarizeActivity(one.comments, one.reviews, at, trustedActors),
  };
};

/** All open pull requests, those that ended lately, and each in `wasOpen`, however long ago it ended. */
export async function readPrs(run: Gh, query: Query, wasOpen: readonly number[]): Promise<Pr[]> {
  const ask = async (args: string[], keys: string[]) =>
    json(await run([...args, "--repo", query.repo, "--json", keys.join(",")]), `${query.repo}: the answer of gh`);
  const listed = list(fields)(await ask(["pr", "list", "--state", "open", "--limit", String(MOST_OPEN)], OPEN), "open");
  const opened: OpenPr[] = [];
  for (const [index, one] of listed.entries()) {
    const pr = open(query)(one, `open[${index}]`);
    const isCut = [one.statusCheckRollup, one.comments, one.reviews].some(part => Array.isArray(part) && part.length >= LONGEST_LIST);
    opened.push(isCut ? open(query)(await ask(["pr", "view", String(pr.number)], OPEN), `pr ${pr.number}`) : pr);
  }
  // "closed" has the merged ones too, newest first. So whatever was opened and merged since the last poll is among them.
  const over = list(ended)(await ask(["pr", "list", "--state", "closed", "--limit", String(RECENTLY_ENDED)], COMMON), "closed");
  const found = new Map<number, Pr>(opened.map(pr => [pr.number, pr]));
  for (const pr of over) if (pr !== null) found.set(pr.number, pr);
  for (const number of wasOpen.filter(one => !found.has(one))) {
    const pr = ended(await ask(["pr", "view", String(number)], COMMON), `pr ${number}`);
    if (pr !== null) found.set(number, pr);
  }
  return [...found.values()].sort((a, b) => a.number - b.number);
}

export type BrokenCommit = { sha: string; checks: Checks };
/** `broken` has the oldest first. */
export type DefaultBranch = { head: string; broken: BrokenCommit[] };

/**
 * How many commits of the default branch are watched. The older a commit, the less likely that its checks still run.
 * Always as many, so that one that was never seen cannot come into view later and be taken for news.
 */
const WATCHED = 20;
/** The history also has what merges brought in, so it is read until it has enough of the branch's own commits. */
const MOST_PAGES = 10;
const inRepo = (query: string, of = "") =>
  `query($owner:String!,$name:String!${of}){repository(owner:$owner,name:$name){${query}}}`;
const HISTORY_QUERY = inRepo(`defaultBranchRef{target{... on Commit{oid history(first:100,after:$after){
  pageInfo{hasNextPage endCursor} nodes{oid parents(first:1){nodes{oid}} statusCheckRollup{state}}}}}}`, ",$after:String");
const CHECKS_QUERY = inRepo(`object(oid:$oid){... on Commit{statusCheckRollup{contexts(first:100,after:$after){
  pageInfo{hasNextPage endCursor} nodes{__typename
    ... on CheckRun{name status conclusion startedAt completedAt checkSuite{workflowRun{workflow{name}}}}
    ... on StatusContext{context state createdAt}}}}}}`, ",$oid:GitObjectID!,$after:String");

const sha = matching(/^[0-9a-f]{40,64}$/);

type Listed = { sha: string; parent: string | null; isGreen: boolean };

const listed: Parse<Listed> = (value, at) => {
  const one = fields(value, at);
  const [parent] = list(fields)(fields(one.parents, `${at}.parents`).nodes, `${at}.parents`);
  const rollup = one.statusCheckRollup;
  return {
    sha: sha(one.oid, `${at}.oid`),
    parent: parent === undefined ? null : sha(parent.oid, `${at}.parents.oid`),
    // Without a check there is no rollup. Any word but this one can hide a failure.
    isGreen: rollup === null || fields(rollup, `${at}.statusCheckRollup`).state === "SUCCESS",
  };
};

/** As `gh pr list` has it, so that one reader does for both. Null if it was cancelled, which by itself breaks nothing. */
const context: Parse<Record<string, unknown> | null> = (value, at) => {
  const one = fields(value, at);
  if (one.__typename !== "CheckRun") return { ...one, startedAt: one.createdAt };
  if (one.conclusion === "CANCELLED") return null;
  const { workflowRun } = fields(one.checkSuite, `${at}.checkSuite`);
  const workflow = workflowRun === null ? null : fields(fields(workflowRun, `${at}.workflowRun`).workflow, `${at}.workflow`);
  return { ...one, workflowName: workflow?.name ?? "" };
};

/** The commits of the default branch itself, not in `told`, that have a failed check. */
export async function readDefaultBranch(run: Gh, repo: string, told: ReadonlySet<string>, now: number): Promise<DefaultBranch | null> {
  const [owner, name] = repo.split("/");
  const at = `${repo}: the answer of gh`;
  const ask = async (query: string, variables: Record<string, string>) => {
    const args = Object.entries({ query, owner, name, ...variables }).flatMap(([key, value]) => ["-f", `${key}=${value}`]);
    const { data } = fields(json(await run(["api", "graphql", ...args]), at), at);
    return fields(fields(data, `${at}.data`).repository, `${at}.repository`);
  };

  const bySha = new Map<string, Listed>();
  let head = "";
  let line: Listed[] = [];
  let cursor: string | null = null;
  for (let page = 0; page < MOST_PAGES && line.length < WATCHED; page++) {
    const { defaultBranchRef } = await ask(HISTORY_QUERY, cursor === null ? {} : { after: cursor });
    // An empty repository.
    if (defaultBranchRef === null) return null;
    const target = fields(fields(defaultBranchRef, at).target, `${at}.target`);
    // The later pages are of the head that the first one had, unless it moved. Then the next look has it.
    head ||= sha(target.oid, `${at}.target.oid`);
    const history = fields(target.history, `${at}.history`);
    for (const one of list(listed)(history.nodes, `${at}.history`)) bySha.set(one.sha, one);
    // By first parents only: a commit that a merge brought in had the checks of its pull request, not of this branch.
    line = [];
    for (let one = bySha.get(head); one !== undefined && line.length < WATCHED; one = bySha.get(one.parent ?? "")) line.push(one);
    const { hasNextPage, endCursor } = fields(history.pageInfo, `${at}.pageInfo`);
    if (hasNextPage !== true) break;
    cursor = text(endCursor, `${at}.endCursor`);
  }

  const broken: BrokenCommit[] = [];
  for (const commit of line.reverse()) {
    if (commit.isGreen || told.has(commit.sha)) continue;
    const found: unknown[] = [];
    let after: string | null = null;
    do {
      const { object } = await ask(CHECKS_QUERY, { oid: commit.sha, ...(after === null ? {} : { after }) });
      const rollup = fields(object, `${at}.object`).statusCheckRollup;
      if (rollup === null) break;
      const page = fields(fields(rollup, at).contexts, `${at}.contexts`);
      found.push(...list(context)(page.nodes, `${at}.contexts`).filter(one => one !== null));
      const { hasNextPage, endCursor } = fields(page.pageInfo, `${at}.pageInfo`);
      after = hasNextPage === true ? text(endCursor, `${at}.endCursor`) : null;
    } while (after !== null);
    const checks = summarize(found, `${at}.contexts`, now);
    if (checks.state === "fail") broken.push({ sha: commit.sha, checks });
  }
  return { head, broken };
}
