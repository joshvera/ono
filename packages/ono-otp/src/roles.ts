import type { EndReason, Lifecycle, MonitorOptions, Run, Session, Signal, Supervision } from "./contract";
import { assignmentFor } from "#otp/assignment";
import { recipient, sameTarget, without, type Draft, type Mail, type Target } from "#otp/draft";
import { dropOwnMail, forget, place, promptOf, releaseMisdirected } from "#otp/mailbox";
import { finish } from "#otp/outcomes";
import { endRuns } from "#otp/runs";
import { aboutOf, format } from "#otp/signals";
import * as stuck from "#otp/stuck";

// ─── The orchestrator is a role ───────────────────────────────────────────────

export function isOrchestrator(draft: Draft, session: string): boolean {
  const project = draft.next.sessions.get(session)?.assignment.projectId;
  if (!project) return false;
  const orchestrator = draft.next.projects.get(project)?.orchestrator ?? "vacant";
  return orchestrator !== "vacant" && orchestrator.session === session;
}

export function vacate(draft: Draft, project: string, reason: EndReason | "moved"): void {
  draft.project(project, { orchestrator: "vacant", vacancyReason: reason });
  releaseMisdirected(draft);
}

/** Fill the role or hand it over. Waiting mail follows the role, except mail about its new holder. */
export function promote(draft: Draft, project: string, session: string): void {
  const found = draft.next.projects.get(project);
  if (!found) return;
  const old = found.orchestrator;
  draft.project(project, { orchestrator: { session }, vacancyReason: null });
  draft.assign(session, assignmentFor(found, "orchestrator"));
  if (old !== "vacant") {
    // Also takes back what only the orchestrator is told.
    draft.assign(old.session, assignmentFor(found, "worker"));
    superviseByRole(draft, old.session, project);
  }
  untell(draft, project, session, old === "vacant" ? null : old.session);
  stuck.untell(draft, project, session);
  releaseMisdirected(draft);
  dropOwnMail(draft);
}

/**
 * A waiting report of the new holder's silence is dropped with its other mail. Nobody has read it, so it does not count:
 * whoever gets the role next hears of it, and so does the old holder if that one message was for both its supervisions.
 */
function untell(draft: Draft, project: string, worker: string, old: string | null): void {
  const reports = draft.next.mailbox.filter(({ source }) =>
    source.type === "signal" && source.kind === "silent" && source.worker === worker);
  const waits = (target: Target) => reports.some(mail => sameTarget(mail.target, target));
  const role = { orchestratorOf: project };
  if (!waits(role)) return;
  const named = old === null || waits({ session: old }) ? null : { session: old };
  draft.next.supervisions = new Map([...draft.next.supervisions].map(([id, supervision]) => {
    const { toldSilence: _told, ...rest } = supervision;
    const isUntold = supervision.worker === worker
      && (sameTarget(supervision.target, role) || (named !== null && sameTarget(supervision.target, named)));
    return [id, isUntold ? rest : supervision];
  }));
}

// ─── Supervision ─────────────────────────────────────────────────────────────

export function supervise(
  draft: Draft, worker: string, target: Target, options: MonitorOptions,
) {
  const old = [...draft.next.supervisions.values()]
    .find(other => other.worker === worker && sameTarget(other.target, target));
  const id = old?.id ?? draft.id("supervision");
  const supervision: Supervision = {
    ...options, id, worker, target, createdAt: old?.createdAt ?? draft.now, updatedAt: draft.now,
    ...(old?.toldSilence !== undefined && { toldSilence: old.toldSilence }),
  };
  draft.next.supervisions = new Map(draft.next.supervisions).set(id, supervision);
  return { supervision, created: !old };
}

const isSupervised = (draft: Draft, worker: string, target: Target) =>
  [...draft.next.supervisions.values()].some(other => other.worker === worker && sameTarget(other.target, target));

export function superviseByRole(draft: Draft, worker: string, project: string): void {
  const target = { orchestratorOf: project };
  if (!isSupervised(draft, worker, target)) supervise(draft, worker, target, {});
}

export function unsupervise(draft: Draft, matches: (supervision: Supervision) => boolean): void {
  draft.next.supervisions = new Map([...draft.next.supervisions].filter(([, other]) => !matches(other)));
}

type Heard = {
  eventId: string; kind: Signal; detail: string;
  /** Of a block. Null is the agent itself. */
  record: string | null;
  /** The turn, if that has just completed and nothing else is to be said. */
  plainTurn: string | null;
  /** Of a turn that failed. */
  run: Run | null;
  /** Whether it uses up a supervision that was for one completion. */
  counts: boolean;
};

/** Store one event's signal for everyone who asked for it. */
export function signal(draft: Draft, worker: Session, heard: Heard): void {
  const { kind } = heard;
  store(draft, worker, heard, [...draft.next.supervisions.values()]
    .filter(({ worker: id, on }) => id === worker.id && (on ?? [kind]).includes(kind)));
}

/** Once per reader, for the role if there is a choice. */
export function store(draft: Draft, worker: Session, heard: Heard, interested: readonly Supervision[]): void {
  const { eventId, kind, detail, record, plainTurn, run, counts } = heard;
  const about = aboutOf(worker);
  const readers = new Set<string>();
  const roleFirst = [...interested].sort((a, b) => Number("session" in a.target) - Number("session" in b.target));
  for (const { id, target, delivery, once } of roleFirst) {
    const reader = recipient(draft.next, target);
    const base = { type: "signal" as const, worker: worker.id, eventId, about };
    const mail: Mail = {
      delivery: delivery ?? "followUp",
      message: `${eventId}.${id}`,
      target,
      text: format(kind, about, worker.id, detail),
      createdAt: draft.now,
      source: kind === "blocked" ? { ...base, kind, record } : kind === "silent" ? { ...base, kind } : { ...base, kind, supervision: id, lines: [{ eventId, detail, plainTurn }], ...(run && { run }) },
    };
    // One stored signal answers all of its reader's supervisions. One nobody got uses up none.
    if (!(reader !== null && readers.has(reader)) && !place(draft, mail, true)) continue;
    if (reader !== null) readers.add(reader);
    if (once && counts) draft.next.supervisions = without(draft.next.supervisions, id);
  }
}

// ─── The end of a session ────────────────────────────────────────────────────

/** Its signals are stored before this. Final: nothing opens the session again. */
export function end(draft: Draft, id: string, ended: Extract<Lifecycle, { type: "ended" }>): void {
  const session = draft.next.sessions.get(id);
  if (!session) return;
  finish(draft, id, null, "unknown");
  endRuns(draft, id);
  draft.next.unplaced = new Map([...draft.next.unplaced].filter(([, o]) => o.key.session !== id));
  draft.next.origins = new Map([...draft.next.origins].filter(([, o]) => o.key.session !== id));
  const project = session.assignment.projectId;
  const held = isOrchestrator(draft, id);
  draft.session(id, {
    ended, ready: false, activeTurn: null, awaitingSubagents: new Map(), blocks: new Map(),
  });
  draft.next.uncleared = draft.next.uncleared.filter(({ key }) => key.session !== id);
  draft.next.pendingClears = draft.next.pendingClears.filter(key => key.session !== id);
  draft.next.failedClears = without(draft.next.failedClears, id);
  draft.next.refusals = without(draft.next.refusals, id);
  draft.next.stops = draft.next.stops.filter(({ stop }) => stop.session !== id);

  unsupervise(draft, other => other.worker === id);
  const role = project ? { orchestratorOf: project } : null;
  // The role has not been told of a silence that this session was told of.
  for (const { id: supervision, target, worker, toldSilence: _told, ...options } of draft.next.supervisions.values()) {
    if (!role || !("session" in target) || target.session !== id) continue;
    draft.next.supervisions = without(draft.next.supervisions, supervision);
    if (!isSupervised(draft, worker, role)) supervise(draft, worker, role, options);
  }

  if (project && held) {
    draft.project(project, { orchestrator: "vacant", vacancyReason: ended.reason });
    draft.next.revision += 1;
  }
  releaseMisdirected(draft);

  // Prompts for this session alone have nobody else to go to. One with an attempt may have been read.
  const attempted = new Map(draft.next.inFlight.filter(({ key }) => key.session === id)
    .map(({ key }) => [key.message, key]));
  const own = [
    ...draft.next.mailbox,
    ...draft.next.inFlight.flatMap(({ mail }) => promptOf(mail) ?? []).filter(({ delivery }) => delivery === "turn"),
  ].filter(({ target }) => "session" in target && target.session === id);
  for (const mail of own) {
    const key = attempted.get(mail.message);
    forget(draft, mail.message);
    draft.submission(mail, key
      ? { status: "unconfirmed", key } : { status: "cancelled" });
    place(draft, mail);
  }
  // onod answers nothing more for these attempts. The role's mail waits for its next holder.
  draft.next.inFlight = draft.next.inFlight.filter(({ key }) => key.session !== id);
}
