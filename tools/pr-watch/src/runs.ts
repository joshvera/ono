// Tells an agent how a workflow run went that it asked about, once for each request. specs/run-watch.spock has the rules.
import type { Gh } from "#pr-watch/github";
import { Refused } from "#pr-watch/ono";
import type { Ono, Receipt } from "#pr-watch/ono";
import { fields, integer, json, list, text } from "#pr-watch/parse";
import type { Looks, Request, Requests, Until } from "#pr-watch/requests";

/** An attempt that has ended, or how many jobs of it have failed so far. Nothing in it was written by a stranger. */
export type Attempt = { conclusion: string } | { failedJobs: number };
export type News = { event: "run-ended" | "run-failing" | "run-unreadable"; facts: string };

const CONCLUSIONS: ReadonlySet<string> = new Set([
  "success", "failure", "cancelled", "skipped", "neutral", "timed_out", "action_required", "startup_failure", "stale",
]);
const FAILED_JOB: ReadonlySet<unknown> = new Set(["failure", "timed_out", "startup_failure"]);
/** How many jobs GitHub gives at once. */
const JOBS_PAGE = 100;

const askFor = async (gh: Gh, { repo, run }: Pick<Request, "repo" | "run">, rest: string) => {
  const at = `${repo} run ${run}: the answer of gh`;
  return { at, answer: fields(json(await gh(["api", `repos/${repo}/actions/runs/${run}${rest}`]), at), at) };
};

export async function latestAttempt(gh: Gh, about: Pick<Request, "repo" | "run">): Promise<number> {
  const { at, answer } = await askFor(gh, about, "");
  return integer(1)(answer.run_attempt, `${at}.run_attempt`);
}

/** The jobs are asked for only if somebody wants to know, and the attempt still runs. */
export async function readAttempt(gh: Gh, about: Pick<Request, "repo" | "run" | "attempt">, withJobs: boolean): Promise<Attempt> {
  const path = `/attempts/${about.attempt}`;
  const { at, answer } = await askFor(gh, about, path);
  integer(about.attempt, about.attempt)(answer.run_attempt, `${at}.run_attempt`);
  if (text(answer.status, `${at}.status`) === "completed") {
    const conclusion = text(answer.conclusion, `${at}.conclusion`);
    // A word that GitHub adds later ends a run all the same.
    return { conclusion: CONCLUSIONS.has(conclusion) ? conclusion.replaceAll("_", " ") : "with a conclusion that run-watch does not know" };
  }
  let failedJobs = 0;
  for (let page = 1; withJobs; page++) {
    const { at, answer } = await askFor(gh, about, `${path}/jobs?per_page=${JOBS_PAGE}&page=${page}`);
    const jobs = list(fields)(answer.jobs, `${at}.jobs`);
    failedJobs += jobs.filter(job => FAILED_JOB.has(job.conclusion)).length;
    if (jobs.length < JOBS_PAGE) break;
  }
  return { failedJobs };
}

/** Null while there is nothing that the request waits for. */
export function newsOf(until: Until, attempt: Attempt): News | null {
  if ("conclusion" in attempt) return { event: "run-ended", facts: `ended: ${attempt.conclusion}.` };
  if (until !== "failure" || attempt.failedJobs === 0) return null;
  const jobs = attempt.failedJobs === 1 ? "1 job has failed" : `${attempt.failedJobs} jobs have failed`;
  return { event: "run-failing", facts: `${jobs}, and the run goes on. Nobody tells you when it ends, unless you ask for that too.` };
}

const unreadable = (looks: number, isUnknown: boolean): News => ({
  event: "run-unreadable",
  facts: `could not be read ${looks} times in a row, ${isUnknown ? "because GitHub finds no such run" : "because `gh` failed"}. `
    + "How it went is not known, and it is not watched any more.",
});

/** Only numbers, fixed words, and what the agent itself has asked for. */
const noticeOf = ({ repo, run, attempt }: Request, { facts }: News): string =>
  `${repo} run ${run}, attempt ${attempt}: ${facts} You asked to be told. Notice from run-watch — verify with `
  + `\`gh run view ${run} --attempt ${attempt} --repo ${repo}\` before acting.`;

export type RunEntry = Pick<Request, "repo" | "run" | "attempt" | "agentId"> & {
  at: string; event: News["event"]; requestId: string;
  /** gone: the agent has ended, or ono-worker does not know it. Nobody was told. */
  result: Receipt | "gone" | "failed";
};

export type RunDeps = {
  gh: Gh;
  ono: Pick<Ono, "prompt">;
  now(): number;
  log(entry: RunEntry): Promise<void>;
  /** For a person. */
  say(line: string): void;
};

/** So that a slow GitHub or ono-worker does not keep pr-watch from its pull requests. What is left comes first at the next look. */
const LONGEST_MS = 60_000;

/** `patience`: after how many looks in a row without an answer that is told. `reads`: the most calls of `gh` for one look. */
export function runWatcher(requests: Requests, deps: RunDeps, { patience = 30, reads: most = 40 } = {}) {
  /** When each run was read last, counted in reads. The one that waited longest goes first. */
  const lastRead = new Map<string, number>();
  let readsSoFar = 0;
  /** What was said to a person, or logged as failed, so that an hour without a network is one line. */
  const said = new Map<string, string>();

  function trouble(about: string, error: unknown): void {
    const message = error instanceof Error ? error.message : "something was thrown that is no error";
    if (said.get(about) !== message) deps.say(`${about}: ${message}`);
    said.set(about, message);
  }

  type Found = { request: Request; news: News };

  /** Reads each run once, however many ask about it. Changes `misses`. */
  async function read(all: readonly Request[], misses: Map<string, number>): Promise<{ found: Found[]; isFine: boolean }> {
    const runs = new Map<string, Request[]>();
    for (const request of all) {
      const key = `${request.repo} run ${request.run}, attempt ${request.attempt}`;
      runs.set(key, [...runs.get(key) ?? [], request]);
    }
    for (const key of lastRead.keys()) if (!runs.has(key)) lastRead.delete(key);
    const waiting = [...runs].sort(([a], [b]) => (lastRead.get(a) ?? 0) - (lastRead.get(b) ?? 0));
    const began = deps.now();
    let calls = 0;
    const gh: Gh = args => { calls += 1; return deps.gh(args); };
    const found: Found[] = [];
    let isFine = true;
    for (const [key, asking] of waiting) {
      if (calls >= most || deps.now() - began > LONGEST_MS) break;
      const [one] = asking;
      if (one === undefined) continue;
      lastRead.set(key, readsSoFar += 1);
      try {
        const attempt = await readAttempt(gh, one, asking.some(({ until }) => until === "failure"));
        for (const request of asking) {
          misses.delete(request.id);
          const news = newsOf(request.until, attempt);
          if (news !== null) found.push({ request, news });
        }
        said.delete(key);
      } catch (error) {
        isFine = false;
        trouble(key, error);
        const message = error instanceof Error ? error.message : "";
        for (const request of asking) {
          const missed = (misses.get(request.id) ?? 0) + 1;
          misses.set(request.id, missed);
          if (missed >= patience) found.push({ request, news: unreadable(missed, message.includes("HTTP 404")) });
        }
        // Every other call would fail as well, and make it last longer.
        if (/rate limit/i.test(message)) break;
      }
    }
    return { found, isFine };
  }

  /** False if it has to be tried again. */
  async function tell({ request, news }: Found): Promise<boolean> {
    const { id, repo, run, attempt, agentId } = request;
    // It may have been cancelled since the look began.
    if (!await requests.has(id)) return true;
    // Whatever the news is by then, a second try is not a second prompt.
    const requestId = `run-watch:${id}`;
    const log = (result: RunEntry["result"]) =>
      deps.log({ at: new Date(deps.now()).toISOString(), repo, run, attempt, event: news.event, agentId, requestId, result });
    let result: Receipt | "gone";
    try {
      result = await deps.ono.prompt(agentId, requestId, noticeOf(request, news));
    } catch (error) {
      if (!(error instanceof Refused && error.isFinal)) {
        const isNew = !said.has(requestId);
        trouble(requestId, error);
        if (isNew) await log("failed");
        return false;
      }
      result = "gone";
    }
    await requests.remove(id);
    said.delete(requestId);
    await log(result);
    return true;
  }

  return {
    /** Looks once at every run that somebody asked about. False if something went wrong. It never throws. */
    async look(): Promise<boolean> {
      try {
        const { requests: all, broken } = await requests.list();
        for (const name of broken) trouble(name, new Error("is no request that run-watch can read, so nobody is told about it"));
        const before: Looks["misses"] = (await requests.looks())?.misses ?? new Map();
        const misses = new Map([...before].filter(([id]) => all.some(request => request.id === id)));
        const { found, isFine } = await read(all, misses);
        const began = deps.now();
        // Before anybody is told, so that a crash does not lose the count.
        await requests.saveLooks({ lookedAt: began, misses });
        let isTold = true;
        for (const one of found) {
          if (deps.now() - began > LONGEST_MS) return false;
          isTold = await tell(one) && isTold;
        }
        said.delete("run-watch");
        return isFine && isTold && broken.length === 0;
      } catch (error) {
        trouble("run-watch", error);
        return false;
      }
    },
  };
}
