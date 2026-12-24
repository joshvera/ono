// What needs a person, worked out from one View. The only thing remembered between views is when an
// entry without a time of its own was first seen.
import type { Moment } from "#web/clock";
import type { ProjectView, SessionView, StopView, UnclearedView, View, WaitView } from "ono-worker/view";
import { HARNESS, STATUS } from "#web/labels";

export const STUCK_AFTER_MS = 60_000;
export const STOP_AFTER_MS = 10_000;

/** The tick at which each submitted attempt, each wait and each stop was first seen. */
export type Sightings = ReadonlyMap<string, number>;

const keyOf = (...parts: readonly string[]) => JSON.stringify(parts);

/** Null unless the tab is submitted. */
function submittedKey({ session, states, clear }: UnclearedView): string | null {
  return states.includes("submitted") && "attempt" in clear ? keyOf("submitted", session, clear.attempt) : null;
}
// Timed here too, because the worker's clock may differ by more than the ten seconds that count.
const stopKey = ({ session, turn, requestedAt }: StopView) => keyOf("stop", session, turn, String(requestedAt));
const waitKey = ({ session, reason, since }: WaitView) => keyOf("wait", session, reason, String(since));

/**
 * Keeps the time of whatever is still there, also across a reconnect: an attempt is submitted once, so
 * seeing it again means that it was all along. A new attempt starts at zero.
 */
export function observe(before: Sightings, view: View, now: Moment): Sightings {
  const keys = [...view.uncleared.map(submittedKey), ...view.waits.map(waitKey), ...view.stops.map(stopKey)];
  return new Map(keys.filter(key => key !== null).map(key => [key, before.get(key) ?? now.tick]));
}

const left = (seen: Sightings, key: string, limit: number, { tick }: Moment) =>
  // The page looks at the clock once a second, so it can be a little behind the sighting.
  Math.min(limit, Math.max(0, limit - (tick - (seen.get(key) ?? tick))));

/** How long a submitted tab still counts as normal. Zero for a tab that needs a person now. */
export function settlingMs(tab: UnclearedView, seen: Sightings, now: Moment): number {
  const key = submittedKey(tab);
  return key === null ? 0 : left(seen, key, STUCK_AFTER_MS, now);
}

export const isStuck = (tab: UnclearedView, seen: Sightings, now: Moment) =>
  tab.states.includes("submitted") && settlingMs(tab, seen, now) === 0;

/**
 * Mail often waits a moment for a composer or an agent. After a minute someone should look, also if it was
 * over before this page was opened. The page's own minute counts too, for a clock that is behind the worker's.
 */
export const isOverdue = (wait: WaitView, seen: Sightings, now: Moment) =>
  now.wall - wait.since >= STUCK_AFTER_MS || left(seen, waitKey(wait), STUCK_AFTER_MS, now) === 0;

/** A stop that pressed nothing has failed at once. Any other gets ten seconds. */
export function hasStopFailed(stop: StopView, seen: Sightings, now: Moment): boolean {
  switch (stop.result) {
    case "lost":
    case "blocked":
    case "unavailable": return true;
    case "already_over": return false;
    case "sent":
    case "uncertain":
    case null: return left(seen, stopKey(stop), STOP_AFTER_MS, now) === 0;
  }
}

// ─── Projects ────────────────────────────────────────────────────────────────

export type Orchestration =
  | { type: "live"; session: SessionView }
  | { type: "vacant" }
  /** It has the role but cannot do anything: it ended or is not in the view. */
  | { type: "gone"; id: string };

export function orchestration({ orchestrator }: ProjectView, { sessions }: View): Orchestration {
  if (orchestrator === null) return { type: "vacant" };
  const session = sessions.find(({ id }) => id === orchestrator);
  return session && session.ended === null ? { type: "live", session } : { type: "gone", id: orchestrator };
}

export const needsOrchestrator = (project: ProjectView, view: View) =>
  !project.archived && orchestration(project, view).type !== "live";

/** Members that could take the role. */
export const candidates = ({ id, orchestrator }: ProjectView, { sessions }: View) =>
  sessions.filter(session => session.projectId === id && session.ended === null && session.id !== orchestrator);

export const isOnline = ({ hosts }: View, id: string) => hosts.some(host => host.id === id && host.online);

const byName = (a: ProjectView, b: ProjectView) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id);

/** Pinned ones first, then by name. */
export const shownProjects = ({ projects }: View) =>
  projects.filter(({ archived }) => !archived).sort((a, b) => Number(b.pinned) - Number(a.pinned) || byName(a, b));

// ─── Sessions ────────────────────────────────────────────────────────────────

export type Group = { id: string; project: ProjectView | null; placement: SessionView["placement"]; sessions: SessionView[] };

export function tabPlacement(session: SessionView, project: ProjectView | null | undefined) {
  return session.placement ?? project?.placement ?? null;
}

export function placementLabel(placement: SessionView["placement"]) {
  if (!placement) return null;
  return placement.group === undefined ? `Split with ${placement.splitWith}` : `Group ${placement.group}`;
}

/** Within each project, list placements in order of their first matching tab (orchestrator first). */
export function groupSessions(view: View, filter = ""): Group[] {
  const words = filter.toLowerCase().split(/\s+/).filter(Boolean);
  const groups = new Map<string, { project: ProjectView | null; sessions: SessionView[] }>();
  const archived = view.projects.filter(project => project.archived).sort(byName);
  for (const project of [...shownProjects(view), ...archived]) groups.set(project.id, { project, sessions: [] });
  const loose = { project: null, sessions: new Array<SessionView>() };
  for (const session of view.sessions) {
    const group = groups.get(session.projectId ?? "") ?? loose;
    const haystack = [
      session.name, session.host, session.workspace, session.id, STATUS[session.status], HARNESS[session.harness],
      group.project?.name ?? "", placementLabel(tabPlacement(session, group.project)),
    ].join("\n").toLowerCase();
    if (words.every(word => haystack.includes(word))) group.sessions.push(session);
  }
  groups.set("", loose);
  const rank = ({ role, ended }: SessionView) => ended ? 2 : role === "orchestrator" ? 0 : 1;
  return [...groups].flatMap(([id, { project, sessions }]) => {
    const placements = new Map<string, Group>();
    sessions.sort((a, b) => rank(a) - rank(b) || b.createdAt - a.createdAt || a.id.localeCompare(b.id));
    for (const session of sessions) {
      const placement = tabPlacement(session, project);
      const key = JSON.stringify([id, placement]);
      const group = placements.get(key);
      if (group) group.sessions.push(session);
      else placements.set(key, { id: key, project, placement, sessions: [session] });
    }
    return [...placements.values()];
  });
}

// ─── Counts ──────────────────────────────────────────────────────────────────

export type Counts = { projects: number; sessions: number; deliveries: number; tabs: number; inbox: number };

/** How many things wait for a person, by section. Nothing that is still normal, or already on its way. */
export function countAttention(view: View, seen: Sightings, now: Moment): Counts {
  return {
    projects: view.projects.filter(project => needsOrchestrator(project, view)).length,
    sessions: 0,
    deliveries: view.unresolved.length,
    tabs: view.uncleared.filter(tab => !tab.clearing && settlingMs(tab, seen, now) === 0).length
      + view.waits.filter(wait => isOverdue(wait, seen, now)).length
      + view.stops.filter(stop => hasStopFailed(stop, seen, now)).length,
    inbox: view.approvals.length + view.questions.length,
  };
}
