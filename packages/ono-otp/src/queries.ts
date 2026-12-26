import type {
  Adoptable, CancelResult, ProjectSnapshot, Queries, Result, Session, State, Stop, Submission, Supervision,
} from "./contract";
import { submissionKey, invalid, nameKey, notFound, recipient } from "#otp/draft";
import { timersOf } from "#otp/timers";
import { waiting } from "#otp/units";

type Lookup<T> = Result<T>;

type Directory = Pick<State, "revision" | "sessions" | "projects">;
type Schedule = Pick<State, "timers" | "mailbox" | "inFlight" | "unresolved">;

export function projects(state: Directory, { includeArchived = true }: Queries["projects_list"]["args"]) {
  const byProject = new Map<string, Session[]>();
  for (const session of state.sessions.values()) {
    const id = session.assignment.projectId;
    if (id === null || session.archived) continue;
    const members = byProject.get(id) ?? [];
    members.push(session);
    byProject.set(id, members);
  }
  const projects = [...state.projects.values()].filter(p => includeArchived || !p.archived)
    .map(project => ({ project, members: byProject.get(project.id) ?? [] }));
  return { revision: state.revision, projects };
}

export function project(state: Directory & Schedule, by: { projectId: string } | { name: string }): Lookup<ProjectSnapshot> {
  const found = "projectId" in by ? state.projects.get(by.projectId)
    : [...state.projects.values()].find(({ name }) => nameKey(name) === nameKey(by.name));
  if (!found) return { ok: false, error: notFound("project", "projectId" in by ? by.projectId : by.name) };
  const members = [...state.sessions.values()].filter(s => !s.archived && s.assignment.projectId === found.id);
  return { ok: true, value: { revision: state.revision, project: found, members, timers: timersOf(state, found.id) } };
}

/**
 * Whether anything waits for this session's tab, itself or as an orchestrator: mail, or a wake that it was sent and has not
 * taken. That can speak only of prompts to a worker, for which there is no mail.
 */
export function waitsFor(state: State, session: string): boolean {
  const sent = [
    ...state.inFlight.filter(({ key }) => key.session === session).flatMap(({ mail }) => mail.source.type === "wake" ? mail.source.events : []),
    ...state.past.filter(wake => wake.session === session && !wake.taken).flatMap(({ events }) => events),
  ];
  return state.mailbox.some(({ target }) => recipient(state, target) === session)
    || waiting(state, sent).some(({ reader }) => reader === session);
}

export type SessionStatus = "starting" | "idle" | "working" | "input_required" | "unavailable" | "archived";

/** Without a setting of its project, and for a worker in none. */
export const SILENT_AFTER_MINUTES = 30;

/** The status that agents_list filters by. */
export function sessionStatus(session: Session): SessionStatus {
  if (session.archived) return "archived";
  if (session.ended) return "unavailable";
  // onod may still say that the agent has gone.
  if (session.adoption === "pending") return "starting";
  if (session.blocks.size > 0) return "input_required";
  // activeTurn may be stale after a host restart, so an open gate wins.
  if (session.ready) return "idle";
  if (session.activeTurn !== null) return "working";
  // Nothing is running. The gate may still be shut, for example by a composer hold. An adopted agent
  // was there before, so it may have nothing to say until somebody clears that.
  return session.sequence === 0 && session.adoption === null ? "starting" : "idle";
}

/**
 * Also while it waits for a person, which is reported as blocked. A turn that is long over shows as open again once the
 * next delivery has shut the gate. That it was open is remembered by the silence.
 */
export function isInTurn(worker: Session): boolean {
  const status = sessionStatus(worker);
  return status === "input_required" || (status === "working" && worker.silence !== null);
}

/** Beside its background jobs a turn stays open although nothing runs that Esc could stop. */
export function rests(state: State, { session: id, turn }: Stop): boolean {
  const session = state.sessions.get(id);
  return session?.ready === true && session.activeTurn === turn;
}

/** By host, for those that are online and can hand an agent over. */
export function adoptable(state: Pick<State, "found" | "sessions">): readonly Adoptable[] {
  return [...state.found].map(([host, agents]) =>
    ({ host, agents: agents.filter(({ session }) => !state.sessions.has(session)) }));
}

/** Oldest first. Filtered before paging, so only the last page is short. Archived sessions only on request. */
export function agents(state: State, by: Queries["agents_list"]["args"]): Lookup<Queries["agents_list"]["value"]> {
  const { projectId, status, cursor, limit = 50 } = by;
  const all = [...state.sessions.values()];
  // The cursor is the last session seen. It keeps its place even if it no longer matches.
  const from = cursor === undefined ? 0 : all.findIndex(({ id }) => id === cursor) + 1;
  if (cursor !== undefined && from === 0) {
    return { ok: false, error: invalid("cursor", "That session is gone. Start again without a cursor.") };
  }
  const matching = all.slice(from).filter(session => {
    const now = sessionStatus(session);
    return (projectId === undefined || session.assignment.projectId === projectId)
      && (status ? status.includes(now) : now !== "archived");
  });
  const items = matching.slice(0, limit);
  return { ok: true, value: { items, cursor: matching.length > limit ? items.at(-1)?.id ?? null : null } };
}

export function submission(state: State, agentId: string, id: string): Lookup<Submission> {
  const value = state.submissions.get(submissionKey(agentId, id));
  if (!value) return { ok: false, error: notFound("submission", id) };
  const { digest: _digest, ...item } = value;
  return { ok: true, value: item };
}

/** A supervisor also matches the role it holds now. */
export function supervisions(state: State, by: { supervisor?: string; worker?: string }): readonly Supervision[] {
  return [...state.supervisions.values()].filter(({ worker, target }) => (by.worker ?? worker) === worker
    && (by.supervisor === undefined || recipient(state, target) === by.supervisor));
}

/**
 * What an agents_cancel that was just applied to this state answers.
 * null means that a stop is on its way and its stop_result is the answer.
 */
export function cancelled(state: State, agentId: string, submissionId?: string): Lookup<CancelResult> | null {
  if (submissionId === undefined) {
    const turn = state.sessions.get(agentId)?.activeTurn ?? null;
    return turn === null ? { ok: true, value: { status: "not_linked" } } : stopped(state, agentId, turn);
  }
  const found = submission(state, agentId, submissionId);
  if (!found.ok) return found;
  switch (found.value.status) {
    // A refused turn was never typed.
    case "busy":
    case "cancelled": return { ok: true, value: { status: "cancelled" } };
    // Still queued after the cancel: an attempt is out and may have been typed.
    case "queued":
    case "unconfirmed": return { ok: true, value: { status: "unconfirmed" } };
    case "delivered": {
      const { key, turn, outcome } = found.value;
      if (turn === null) return { ok: true, value: { status: "not_linked" } };
      if (outcome !== null) {
        return { ok: true, value: { status: "stop", stop: { session: key.session, turn }, result: "already_over" } };
      }
      return stopped(state, key.session, turn);
    }
  }
}

function stopped(state: State, session: string, turn: string): Lookup<CancelResult> | null {
  const stop = { session, turn };
  if (recipient(state, stop) === null) return { ok: true, value: { status: "stop", stop, result: "already_over" } };
  const asked = state.stops.find(entry => entry.stop.session === session && entry.stop.turn === turn);
  // No stop was asked for, or only while the agent asked something, which is over once it rests.
  const isUnanswered = !asked || asked.result === "blocked";
  const result = isUnanswered && rests(state, stop) ? "unavailable" : asked?.result ?? null;
  return result === null ? null : { ok: true, value: { status: "stop", stop, result } };
}
