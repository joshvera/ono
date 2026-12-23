import type { State, TurnOutcome, Unresolved } from "./contract";
import { without, type Draft, type Pending } from "#otp/draft";

export function pruneTurns(draft: Draft): void {
  const { next } = draft;
  if (!next.endedTurns.size) return;
  const waiting = new Set<string>();
  for (const pending of [...next.inFlight, ...next.unresolved]) {
    if (pending.mail.source.type === "prompt" && pending.turn === null) waiting.add(pending.key.session);
  }
  for (const item of next.submissions.values()) {
    if (item.status === "delivered" && item.turn === null && item.outcome === null) waiting.add(item.key.session);
  }
  for (const session of next.endedTurns.keys()) {
    if (!waiting.has(session)) next.endedTurns = without(next.endedTurns, session);
  }
}

export function linkedOutcome(state: State, key: Unresolved, turn: string): TurnOutcome | null {
  return state.endedTurns.get(key.session)?.get(turn) ?? null;
}

// A null turn closes every remaining outcome at session end.
export function finish(draft: Draft, session: string, turn: string | null, outcome: TurnOutcome): void {
  const state = draft.next;
  if (turn === null) {
    state.endedTurns = without(state.endedTurns, session);
  } else {
    // pruneTurns drops this history in the same transition if no link is outstanding.
    const ends = new Map(state.endedTurns.get(session));
    if (!ends.has(turn)) ends.set(turn, outcome);
    state.endedTurns = new Map(state.endedTurns).set(session, ends);
  }
  // A linked attempt may still be waiting to win after a handover.
  const settle = (p: Pending): Pending =>
    p.key.session === session && p.turn === turn && p.outcome === null ? { ...p, outcome } : p;
  state.inFlight = state.inFlight.map(settle);
  state.unresolved = state.unresolved.map(settle);
  let updated;
  for (const [id, item] of state.submissions) {
    if (item.status !== "delivered" || item.key.session !== session || item.outcome !== null) continue;
    if (turn !== null && item.turn !== turn) continue;
    updated ??= new Map(state.submissions);
    updated.set(id, { ...item, outcome, updatedAt: draft.now });
  }
  if (updated) state.submissions = updated;
}
