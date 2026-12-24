import type { Config, Repo } from "#pr-watch/config";
import { diff, settle } from "#pr-watch/diff";
import type { Snapshot, Wake } from "#pr-watch/diff";
import { readPrs } from "#pr-watch/github";
import type { Gh, Pr } from "#pr-watch/github";
import type { Ono, Receipt } from "#pr-watch/ono";
import type { RepoState, State } from "#pr-watch/state";

const HOUR = 3_600_000;

export type Entry = {
  at: string; repo: string; pr: number; headSha: string; event: string; projectId: string; requestId: string;
  /** Null if nobody was asked. */
  orchestrator: string | null;
  result: Receipt | "vacant" | "capped" | "failed";
};

export type Deps = {
  gh: Gh;
  ono: Ono;
  now(): number;
  save(state: State): Promise<void>;
  /** For the wake log. */
  log(entry: Entry): Promise<void>;
  /** For a person. */
  say(line: string): void;
};

/** The state is changed in place, and saved before anything is logged. */
export function watcher(config: Pick<Config, "repos" | "maxWakesPerHour">, state: State, deps: Deps) {
  /** What did not go out is tried at every poll, and logged once. */
  const logged = new Set<string>();
  /** By repository, so that an hour without a network is one line. */
  const troubles = new Map<string, string>();

  function trouble(repo: string, error: unknown): void {
    const message = error instanceof Error ? error.message : "something was thrown that is no error";
    if (troubles.get(repo) !== message) deps.say(`${repo}: ${message}`);
    troubles.set(repo, message);
  }

  /** False if nothing more should be sent now. */
  async function deliver(name: string, { projectId }: Repo, known: RepoState, pr: Pr, wake: Wake): Promise<boolean> {
    const log = async (result: Entry["result"], orchestrator: string | null) => {
      const key = `${wake.requestId} ${result}`;
      if (logged.has(key)) return;
      logged.add(key);
      await deps.log({
        at: new Date(deps.now()).toISOString(), repo: name, pr: pr.number, headSha: pr.headSha, event: wake.event,
        projectId, requestId: wake.requestId, orchestrator, result,
      });
    };
    const recent = (state.wakes.get(projectId) ?? []).filter(at => deps.now() - at < HOUR);
    if (recent.length >= config.maxWakesPerHour) {
      await log("capped", null);
      return true;
    }
    let orchestrator: string | null = null;
    let receipt: Receipt;
    try {
      orchestrator = await deps.ono.orchestrator(projectId);
      if (orchestrator === null) {
        await log("vacant", null);
        return true;
      }
      receipt = await deps.ono.prompt(orchestrator, wake.requestId, wake.text);
    } catch (error) {
      trouble(name, error);
      await log("failed", orchestrator);
      return false;
    }
    const snapshot = known.prs.get(pr.number);
    if (snapshot !== undefined) known.prs.set(pr.number, settle(snapshot, [wake]));
    state.wakes.set(projectId, [...recent, deps.now()]);
    await deps.save(state);
    await log(receipt, orchestrator);
    return true;
  }

  async function look(name: string, repo: Repo): Promise<boolean> {
    const now = deps.now();
    const known = state.repos.get(name);
    const wasOpen = [...known?.prs ?? []].filter(([, { state }]) => state === "OPEN").map(([number]) => number);
    let prs: Pr[];
    try {
      prs = await readPrs(deps.gh, { repo: name, trustedActors: repo.trustedActors, now }, wasOpen);
    } catch (error) {
      trouble(name, error);
      return false;
    }
    if (known === undefined) {
      const open = prs.filter(pr => pr.state === "OPEN");
      state.repos.set(name, { baselinedAt: now, prs: new Map(open.map(pr => [pr.number, silently(name, null, pr)])) });
      await deps.save(state);
      deps.say(`${name}: baseline of ${open.length} open pull requests, nobody is woken`);
      return true;
    }
    const news: { pr: Pr; wake: Wake }[] = [];
    for (const pr of prs) {
      const last = known.prs.get(pr.number) ?? null;
      if (last === null && pr.createdAt < known.baselinedAt) {
        // It had ended before the baseline. If it is open now, somebody reopened it.
        if (pr.state === "OPEN") known.prs.set(pr.number, silently(name, null, pr));
        continue;
      }
      const { snapshot, wakes } = diff(name, last, pr);
      known.prs.set(pr.number, snapshot);
      news.push(...wakes.map(wake => ({ pr, wake })));
    }
    await deps.save(state);
    for (const { pr, wake } of news) {
      if (!await deliver(name, repo, known, pr, wake)) return false;
    }
    troubles.delete(name);
    return true;
  }

  return {
    /** Looks at every repository once. False if one of them had trouble. */
    async poll(): Promise<boolean> {
      let isFine = true;
      for (const [name, repo] of config.repos) isFine = await look(name, repo) && isFine;
      return isFine;
    },
  };
}

function silently(repo: string, last: Snapshot | null, pr: Pr): Snapshot {
  const { snapshot, wakes } = diff(repo, last, pr);
  return settle(snapshot, wakes);
}
