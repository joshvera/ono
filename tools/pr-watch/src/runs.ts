// Tells an agent how a workflow run went that it asked about, once for each request. specs/run-watch.spock has the rules.
import type { Gh } from "#pr-watch/github";
import { Refused } from "#pr-watch/ono";
import type { Ono, Receipt } from "#pr-watch/ono";
import { fields, integer, json, list, text } from "#pr-watch/parse";
import type { Looks, Request, Requests } from "#pr-watch/requests";

/** Nothing in it was written by a stranger. */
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

type About = Pick<Request, "repo" | "run" | "attempt">;

/** How the attempt has ended, or null while it goes on. */
export async function readEnd(gh: Gh, about: About): Promise<News | null> {
  const path = `/attempts/${about.attempt}`;
  const { at, answer } = await askFor(gh, about, path);
  integer(about.attempt, about.attempt)(answer.run_attempt, `${at}.run_attempt`);
  if (text(answer.status, `${at}.status`) !== "completed") return null;
  const conclusion = text(answer.conclusion, `${at}.conclusion`);
  // A word that GitHub adds later ends a run all the same.
  const how = CONCLUSIONS.has(conclusion) ? conclusion.replaceAll("_", " ") : "with a conclusion that run-watch does not know";
  return { event: "run-ended", facts: `ended: ${how}.` };
}

/** Null while no job of the attempt has failed. The first that did is enough: the pages behind it are not read. */
export async function readFailedJob(gh: Gh, about: About): Promise<News | null> {
  for (let page = 1; ; page++) {
    const { at, answer } = await askFor(gh, about, `/attempts/${about.attempt}/jobs?per_page=${JOBS_PAGE}&page=${page}`);
    const jobs = list(fields)(answer.jobs, `${at}.jobs`);
    if (jobs.some(job => FAILED_JOB.has(job.conclusion))) {
      return { event: "run-failing", facts: "a job has failed, and the run goes on. Nobody tells you when it ends, unless you ask for that too." };
    }
    if (jobs.length < JOBS_PAGE) return null;
  }
}

/** How many calls GitHub still takes this hour. To ask that costs none. Null if it does not say. */
async function callsLeft(gh: Gh): Promise<number | null> {
  try {
    const { resources } = fields(json(await gh(["api", "rate_limit"]), "rate_limit"), "rate_limit");
    return integer(0)(fields(fields(resources, "resources").core, "core").remaining, "remaining");
  } catch {
    // The runs are read all the same. If that fails as well, it counts.
    return null;
  }
}

const unreadable = (looks: number, isUnknown: boolean): News => ({
  event: "run-unreadable",
  facts: `could not be read ${looks} times in a row, ${isUnknown ? "because GitHub finds no such run" : "because the answers of `gh` were missing or incomplete"}. `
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

/** For all of a look, so that a slow GitHub or ono-worker does not make it last for ever. What is left comes first at the next. */
const LONGEST_MS = 60_000;
/** pr-watch, agents and people use the same 5000 calls an hour. The last ones are left to them. */
const RESERVE = 1_000;

/** A look may make no more calls of gh. */
class Spent extends Error {}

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
  async function read(all: readonly Request[], misses: Map<string, number>, began: number): Promise<{ found: Found[]; isFine: boolean }> {
    const runs = new Map<string, Request[]>();
    for (const request of all) {
      // GitHub does not tell names apart by case.
      const key = `${request.repo.toLowerCase()} run ${request.run}, attempt ${request.attempt}`;
      runs.set(key, [...runs.get(key) ?? [], request]);
    }
    for (const key of lastRead.keys()) if (!runs.has(key)) lastRead.delete(key);
    const found: Found[] = [];
    if (runs.size === 0) return { found, isFine: true };
    const left = await callsLeft(deps.gh);
    if (left !== null && left < RESERVE) {
      trouble("GitHub", new Error(`fewer than ${RESERVE} calls are left this hour, so no run is read until there are more`));
      return { found, isFine: false };
    }
    said.delete("GitHub");

    let calls = 0;
    const gh: Gh = async args => {
      if (calls >= most || deps.now() - began > LONGEST_MS) throw new Spent("it takes more calls or time than one look has");
      calls += 1;
      return deps.gh(args);
    };
    let isFine = true;
    let isOver = false;
    /** What was read of a run, and who waited for just that. */
    const settle = (asking: readonly Request[], news: News | null) => {
      for (const request of asking) {
        misses.delete(request.id);
        if (news !== null) found.push({ request, news });
      }
    };
    const waiting = [...runs].sort(([a], [b]) => (lastRead.get(a) ?? 0) - (lastRead.get(b) ?? 0));
    for (const [index, [key, asking]] of waiting.entries()) {
      const [about] = asking;
      if (about === undefined) continue;
      let unanswered = asking;
      try {
        const end = await readEnd(gh, about);
        // Only they need the jobs, so only they miss something if those cannot be read.
        const early = end === null ? asking.filter(({ until }) => until === "failure") : [];
        settle(asking.filter(request => !early.includes(request)), end);
        unanswered = early;
        if (early.length > 0) settle(early, await readFailedJob(gh, about));
        said.delete(key);
      } catch (error) {
        // It is the first one at the next look, and has all of that. If that is not enough either, it counts.
        if (error instanceof Spent && index > 0) break;
        isFine = false;
        trouble(key, error);
        const message = error instanceof Error ? error.message : "";
        for (const request of unanswered) {
          const missed = (misses.get(request.id) ?? 0) + 1;
          misses.set(request.id, missed);
          if (missed >= patience) found.push({ request, news: unreadable(missed, message.includes("HTTP 404")) });
        }
        // Every other call would fail as well, and make it last longer.
        isOver = error instanceof Spent || /rate limit/i.test(message);
      }
      lastRead.set(key, readsSoFar += 1);
      if (isOver) break;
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
      const began = deps.now();
      try {
        const { requests: all, broken } = await requests.list();
        for (const name of broken) trouble(name, new Error("is no request that run-watch can read, so nobody is told about it"));
        const before: Looks["misses"] = (await requests.looks())?.misses ?? new Map();
        const misses = new Map([...before].filter(([id]) => all.some(request => request.id === id)));
        const { found, isFine } = await read(all, misses, began);
        // Before anybody is told, so that a crash does not lose the count.
        await requests.saveLooks({ lookedAt: deps.now(), misses });
        let isTold = true;
        for (const [index, one] of found.entries()) {
          // One is told in any case. Otherwise a GitHub that is always slow would keep everybody waiting for ever.
          if (index > 0 && deps.now() - began > LONGEST_MS) return false;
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
