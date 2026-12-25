import type { Config, HostWatch, Repo } from "#pr-watch/config";
import { baseline, broken, diff, settle } from "#pr-watch/diff";
import type { Notice, Wake } from "#pr-watch/diff";
import { readDefaultBranch, readPrs } from "#pr-watch/github";
import type { DefaultBranch, Gh, Pr } from "#pr-watch/github";
import { SILENT_AFTER, silent } from "#pr-watch/heartbeat";
import type { Ono, Receipt } from "#pr-watch/ono";
import type { RepoState, State } from "#pr-watch/state";

const HOUR = 3_600_000;
/** Many more than the history that is read has. */
const MOST_TOLD = 200;
/** Stands where a repository would. None can have this name. */
const HOST_WATCH = "host-watch";

export type Entry = {
  at: string;
  /** Or "host-watch". */
  repo: string;
  /** Null for the default branch. */
  pr: number | null;
  /** Null for host-watch. */
  headSha: string | null;
  event: string; projectId: string; requestId: string;
  /** Null if nobody was asked. */
  orchestrator: string | null;
  result: Receipt | "vacant" | "capped" | "failed";
};

export type Deps = {
  gh: Gh;
  ono: Ono;
  /** When the file was last touched, in seconds since 1970, or null if there is none. */
  heartbeat(path: string): Promise<number | null>;
  now(): number;
  save(state: State): Promise<void>;
  /** For the wake log. */
  log(entry: Entry): Promise<void>;
  /** For a person. */
  say(line: string): void;
};

/** The state is changed in place, and saved before anything is logged. */
export function watcher(config: Pick<Config, "repos" | "maxWakesPerHour" | "hostWatch">, state: State, deps: Deps) {
  /** What did not go out is tried at every poll, and logged once. */
  const logged = new Set<string>();
  /** By repository, so that an hour without a network is one line. */
  const troubles = new Map<string, string>();
  /** The heartbeat of host-watch at the last look, and whether it was too old then. */
  let lastBeat: { beat: number | null; wasOld: boolean } | undefined;

  function trouble(repo: string, error: unknown): void {
    const message = error instanceof Error ? error.message : "something was thrown that is no error";
    if (troubles.get(repo) !== message) deps.say(`${repo}: ${message}`);
    troubles.set(repo, message);
  }

  /** False if nothing more should be sent now. */
  async function deliver(
    name: string, { projectId }: Pick<Repo, "projectId">, about: Pick<Entry, "pr" | "headSha">, notice: Notice, settled: () => void,
    troubled = name,
  ): Promise<boolean> {
    const log = async (result: Entry["result"], orchestrator: string | null) => {
      const key = `${notice.requestId} ${result}`;
      if (logged.has(key)) return;
      logged.add(key);
      await deps.log({
        at: new Date(deps.now()).toISOString(), repo: name, ...about, event: notice.event,
        projectId, requestId: notice.requestId, orchestrator, result,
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
      receipt = await deps.ono.prompt(orchestrator, notice.requestId, notice.text);
    } catch (error) {
      trouble(troubled, error);
      await log("failed", orchestrator);
      return false;
    }
    settled();
    state.wakes.set(projectId, [...recent, deps.now()]);
    await deps.save(state);
    await log(receipt, orchestrator);
    return true;
  }

  const remember = (name: string, shas: readonly string[]) =>
    state.told.set(name, [...state.told.get(name) ?? [], ...shas].slice(-MOST_TOLD));

  async function lookAtHostWatch({ projectId, heartbeat }: HostWatch): Promise<boolean> {
    let beat: number | null;
    try {
      beat = await deps.heartbeat(heartbeat);
    } catch (error) {
      trouble(HOST_WATCH, error);
      return false;
    }
    const now = deps.now();
    const wasOld = lastBeat?.beat === beat && lastBeat.wasOld;
    const since = state.missingSince ?? now;
    const isOld = now - (beat === null ? since : beat * 1_000) > SILENT_AFTER;
    lastBeat = { beat, wasOld: isOld };
    const missingSince = beat === null ? since : null;
    const silence = beat !== null && !isOld ? null : state.silence;
    if (missingSince !== state.missingSince || silence !== state.silence) {
      state.missingSince = missingSince;
      state.silence = silence;
      await deps.save(state);
    }
    if (!isOld) {
      troubles.delete(HOST_WATCH);
      return true;
    }
    // A file that is removed after it was told to be old is no news.
    const isTold = state.silence !== null && (beat === null || beat === state.silence);
    // Right after the machine slept the file is old, though all is well. So it has to be old at two looks in a row.
    if (!wasOld || isTold) return true;
    if (!await deliver(HOST_WATCH, { projectId }, { pr: null, headSha: null }, silent(beat, since, now), () => { state.silence = beat ?? 0; })) return false;
    troubles.delete(HOST_WATCH);
    return true;
  }

  async function lookAtDefaultBranch(name: string, repo: Repo): Promise<boolean> {
    // Opting in again later starts from a new baseline.
    if (!repo.defaultBranch) {
      state.told.delete(name);
      return true;
    }
    const key = `${name} default branch`;
    const told = state.told.get(name);
    let branch: DefaultBranch | null;
    try {
      branch = await readDefaultBranch(deps.gh, name, new Set(told), deps.now());
    } catch (error) {
      trouble(key, error);
      return false;
    }
    if (branch === null) {
      troubles.delete(key);
      return true;
    }
    if (told === undefined) {
      remember(name, branch.broken.map(({ sha }) => sha));
      await deps.save(state);
      deps.say(`${name}: baseline of the default branch, failed commits: ${branch.broken.length}, nobody is woken`);
      troubles.delete(key);
      return true;
    }
    for (const commit of branch.broken) {
      const notice = broken(name, branch.head, commit);
      if (!await deliver(name, repo, { pr: null, headSha: commit.sha }, notice, () => remember(name, [commit.sha]), key)) return false;
    }
    troubles.delete(key);
    return true;
  }

  async function look(name: string, repo: Repo): Promise<boolean> {
    const now = deps.now();
    const known = state.repos.get(name);
    const wasOpen = [...known?.prs ?? []].filter(([, { state }]) => state === "OPEN").map(([number]) => number);
    let prs: Pr[];
    try {
      const { trustedActors, passWhenRequired } = repo;
      prs = await readPrs(deps.gh, { repo: name, trustedActors, now, passWhenRequired }, wasOpen);
    } catch (error) {
      trouble(name, error);
      return false;
    }
    const isBlind = lookAtRequired(name, prs);
    if (known === undefined) {
      const open = prs.filter(pr => pr.state === "OPEN");
      state.repos.set(name, { baselinedAt: now, prs: new Map(open.map(pr => [pr.number, baseline(name, pr)])) });
      await deps.save(state);
      deps.say(`${name}: baseline of ${open.length} open pull requests, nobody is woken`);
      return !isBlind;
    }
    const news: { pr: Pr; wake: Wake }[] = [];
    for (const pr of prs) {
      const last = known.prs.get(pr.number) ?? null;
      if (last === null && pr.createdAt < known.baselinedAt) {
        // It had ended before the baseline. If it is open now, somebody reopened it.
        if (pr.state === "OPEN") known.prs.set(pr.number, baseline(name, pr));
        continue;
      }
      const { snapshot, wakes } = diff(name, last, pr, repo.mute);
      known.prs.set(pr.number, snapshot);
      news.push(...wakes.map(wake => ({ pr, wake })));
    }
    await deps.save(state);
    for (const { pr, wake } of news) {
      const settled = () => {
        const snapshot = known.prs.get(pr.number);
        if (snapshot !== undefined) known.prs.set(pr.number, settle(snapshot, [wake]));
      };
      if (!await deliver(name, repo, { pr: pr.number, headSha: pr.headSha }, wake, settled)) return false;
    }
    troubles.delete(name);
    return !isBlind;
  }

  /** Says once if what a base branch requires cannot be read. True while it cannot. */
  function lookAtRequired(name: string, prs: readonly Pr[]): boolean {
    const key = `${name} required checks`;
    const asked = prs.flatMap(pr => pr.state === "OPEN" && pr.required !== null ? [pr.required] : []);
    const failed = asked.find(one => "unreadable" in one);
    if (failed !== undefined) {
      const why = `cannot read what a base branch requires, so a pass waits until it can, and after 30 minutes that is told: ${failed.unreadable}`;
      trouble(key, new Error(why));
      return true;
    }
    // With nothing to ask about, nothing is known to be better.
    if (asked.length > 0) troubles.delete(key);
    return false;
  }

  return {
    /** Looks at host-watch and at every repository once. False if one of them had trouble. */
    async poll(): Promise<boolean> {
      // First, because it needs no GitHub.
      let isFine = config.hostWatch === null || await lookAtHostWatch(config.hostWatch);
      for (const [name, repo] of config.repos) {
        // First, so that a broken branch is told before the hourly cap is used up. Trouble with one does not stop the other.
        isFine = await lookAtDefaultBranch(name, repo) && isFine;
        isFine = await look(name, repo) && isFine;
      }
      return isFine;
    },
  };
}
