import type { Config, HostWatch, Repo } from "#pr-watch/config";
import { deliverer, noNews, remember } from "#pr-watch/deliver";
import type { DeliverDeps, News, Pending } from "#pr-watch/deliver";
import { baseline, broken, diff } from "#pr-watch/diff";
import type { Snapshot } from "#pr-watch/diff";
import { readDefaultBranch, readPrs } from "#pr-watch/github";
import type { DefaultBranch, Gh, Pr } from "#pr-watch/github";
import { SILENT_AFTER, silent } from "#pr-watch/heartbeat";
import type { State } from "#pr-watch/state";

/** Stands where a repository would. None can have this name. */
const HOST_WATCH = "host-watch";

export type Deps = DeliverDeps & {
  gh: Gh;
  /** When the file was last touched, in seconds since 1970, or null if there is none. */
  heartbeat(path: string): Promise<number | null>;
  /** For a person. */
  say(line: string): void;
};

/** The state is changed in place, and saved before anything is logged. */
export function watcher(
  config: Pick<Config, "repos" | "maxWakesPerHour" | "hostWatch">, state: State, deps: Deps, limits: Parameters<typeof deliverer>[3] = {},
) {
  const deliver = deliverer(config, state, deps, limits);
  for (const [projectId, { tries }] of state.sending) for (const { ifTaken } of tries) {
    // What belongs to another project by now is told to that one, and no answer from this one may undo it.
    const isElsewhere = (owner: string | undefined) => owner !== undefined && owner !== projectId;
    for (const name of ifTaken.prs.keys()) if (isElsewhere(config.repos.get(name)?.projectId)) ifTaken.prs.delete(name);
    if (isElsewhere(config.hostWatch?.projectId)) ifTaken.silence = null;
  }
  /** By repository, so that an hour without a network is one line. */
  const troubles = new Map<string, string>();
  /** The heartbeat of host-watch at the last look, and whether it was too old then. */
  let lastBeat: { beat: number | null; wasOld: boolean } | undefined;

  function trouble(repo: string, error: unknown): void {
    const message = error instanceof Error ? error.message : "something was thrown that is no error";
    if (troubles.get(repo) !== message) deps.say(`${repo}: ${message}`);
    troubles.set(repo, message);
  }

  const triesOf = ({ projectId }: { projectId: string }) => state.sending.get(projectId)?.tries ?? [];

  // Each look adds what is news and has not been told. It is false if there was trouble.

  async function lookAtHostWatch(hostWatch: HostWatch, { pending }: News): Promise<boolean> {
    let beat: number | null;
    try {
      beat = await deps.heartbeat(hostWatch.heartbeat);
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
    // Once it beats again, nothing that was told about its silence counts any more.
    const over = beat !== null && !isOld ? [state, ...triesOf(hostWatch).map(({ ifTaken }) => ifTaken)].filter(({ silence }) => silence !== null) : [];
    if (missingSince !== state.missingSince || over.length > 0) {
      state.missingSince = missingSince;
      for (const one of over) one.silence = null;
      await deps.save(state);
    }
    troubles.delete(HOST_WATCH);
    if (!isOld) return true;
    // A file that is removed after it was told to be old is no news.
    const isTold = state.silence !== null && (beat === null || beat === state.silence);
    // Right after the machine slept the file is old, though all is well. So it has to be old at two looks in a row.
    if (wasOld && !isTold) pending.push({ ...silent(beat, since, now), repo: HOST_WATCH, about: "host-watch", silence: beat ?? 0 });
    return true;
  }

  async function lookAtDefaultBranch(name: string, repo: Repo, { pending }: News): Promise<boolean> {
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
    troubles.delete(key);
    if (branch === null) return true;
    if (told === undefined) {
      remember(state, name, branch.broken.map(({ sha }) => sha));
      await deps.save(state);
      deps.say(`${name}: baseline of the default branch, failed commits: ${branch.broken.length}, nobody is woken`);
      return true;
    }
    for (const commit of branch.broken) {
      pending.push({ ...broken(name, branch.head, commit), repo: name, about: "branch", headSha: commit.sha });
    }
    return true;
  }

  async function look(name: string, repo: Repo, news: News): Promise<boolean> {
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
    troubles.delete(name);
    const isBlind = lookAtRequired(name, prs);
    if (known === undefined) {
      const open = prs.filter(pr => pr.state === "OPEN");
      state.repos.set(name, { baselinedAt: now, prs: new Map(open.map(pr => [pr.number, baseline(name, pr)])) });
      await deps.save(state);
      deps.say(`${name}: baseline of ${open.length} open pull requests, nobody is woken`);
      return !isBlind;
    }
    for (const pr of prs) {
      const last = known.prs.get(pr.number) ?? null;
      if (last === null && pr.createdAt < known.baselinedAt) {
        // It had ended before the baseline. If it is open now, somebody reopened it.
        if (pr.state === "OPEN") known.prs.set(pr.number, baseline(name, pr));
        continue;
      }
      const update = (prs: Map<number, Snapshot>, before: Snapshot | null): Pending[] => {
        const { snapshot, wakes } = diff(name, before, pr, repo.mute);
        prs.set(pr.number, snapshot);
        return wakes.map(wake => ({ ...wake, repo: name, about: "pull", pr: pr.number }));
      };
      news.pending.push(...update(known.prs, last));
      for (const one of triesOf(repo)) {
        const prs = one.ifTaken.prs.get(name);
        const before = prs?.get(pr.number);
        if (prs === undefined || before === undefined) continue;
        const wakes = update(prs, before);
        if (wakes.length > 0) news.ifTaken.set(one, [...news.ifTaken.get(one) ?? [], ...wakes]);
      }
    }
    await deps.save(state);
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
    /** Looks at everything once, one project after the other, and sends each of them one message at most. False if there was trouble. */
    async poll(): Promise<boolean> {
      const { hostWatch, repos } = config;
      let isFine = true;
      for (const projectId of new Set([...hostWatch === null ? [] : [hostWatch.projectId], ...[...repos.values()].map(repo => repo.projectId)])) {
        const news = noNews();
        if (hostWatch?.projectId === projectId) isFine = await lookAtHostWatch(hostWatch, news) && isFine;
        for (const [name, repo] of repos) {
          if (repo.projectId !== projectId) continue;
          // Trouble with one does not stop the other, nor the message about what could be read.
          isFine = await lookAtDefaultBranch(name, repo, news) && isFine;
          isFine = await look(name, repo, news) && isFine;
        }
        const key = `project ${projectId}`;
        if (await deliver(projectId, news, error => trouble(key, error))) troubles.delete(key);
        else isFine = false;
      }
      return isFine;
    },
  };
}
