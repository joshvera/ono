import type { CancelResult, Project, Result, State, Submission, Supervision } from "./contract";
import { notFound, recipient } from "#otp/draft";

type Lookup<T> = Result<T>;

export function project(state: State, by: { projectId: string } | { name: string }): Lookup<Project> {
  const key = (name: string) => name.normalize("NFC").toLowerCase();
  const found = "projectId" in by ? state.projects.get(by.projectId)
    : [...state.projects.values()].find(({ name }) => key(name) === key(by.name));
  return found ? { ok: true, value: found }
    : { ok: false, error: notFound("project", "projectId" in by ? by.projectId : by.name) };
}

export function submission(state: State, id: string): Lookup<Submission> {
  const value = state.submissions.get(id);
  return value ? { ok: true, value } : { ok: false, error: notFound("submission", id) };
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
  const found = submission(state, submissionId);
  if (!found.ok) return found;
  switch (found.value.status) {
    // A refused turn was never typed.
    case "busy":
    case "cancelled": return { ok: true, value: { status: "cancelled" } };
    // Still queued after the cancel: an attempt is out and may have been typed.
    case "queued":
    case "unconfirmed": return { ok: true, value: { status: "unconfirmed" } };
    case "delivered": {
      const { key, turn } = found.value;
      return turn === null ? { ok: true, value: { status: "not_linked" } } : stopped(state, key.session, turn);
    }
  }
}

function stopped(state: State, session: string, turn: string): Lookup<CancelResult> | null {
  const stop = { session, turn };
  if (recipient(state, stop) === null) return { ok: true, value: { status: "stop", stop, result: "already_over" } };
  const result = state.stops.find(entry => entry.stop.session === session && entry.stop.turn === turn)?.result ?? null;
  return result === null ? null : { ok: true, value: { status: "stop", stop, result } };
}
