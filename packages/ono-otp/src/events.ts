import type { Event, Session, State } from "./contract";
import { notFound, without, type Draft, type Refusal } from "#otp/draft";
import { finish } from "#otp/outcomes";
import { follow } from "#otp/runs";
import { eraseEnded } from "#otp/host";
import { replaceBlocks } from "#otp/mailbox";
import { end, signal } from "#otp/roles";
import { describe } from "#otp/signals";
import * as causes from "#otp/causes";
import * as silence from "#otp/silence";

/** One session's events in order, each once. The acknowledgement lets onod forget it. */
export function ingest(draft: Draft, event: Event): Refusal {
  const ack = () => draft.effects.push({ type: "ack_event", session: event.session, id: event.id });
  // Before the session lookup: a resent event can outlive an erased session.
  if (draft.next.seenEvents.has(event.id)) {
    ack();
    return undefined;
  }
  const session = draft.next.sessions.get(event.session);
  if (!session) return notFound("session", event.session);
  const expected = session.sequence + 1;
  if (event.sequence !== expected) return { code: "sequence_gap", session: session.id, expected };
  draft.next.seenEvents = new Set(draft.next.seenEvents).add(event.id);
  const { type } = event.event;
  const isTurn = type === "working" || type === "turn_ended" || type === "gap" || type === "continued";
  draft.session(session.id, { sequence: expected, ...(isTurn && { lastTurn: expected }) });
  if (!session.ended) apply(draft, session, event);
  ack();
  return undefined;
}

function apply(draft: Draft, session: Session, { id, sequence, event }: Event): void {
  const worker = session.id;
  if (event.type === "failure_explained") {
    causes.explain(draft, session, id, event);
    return;
  }
  if (event.type === "working" || event.type === "turn_ended" || event.type === "ended") causes.forget(draft, worker);
  // What a later event replaces goes before the event's own signal is stored.
  switch (event.type) {
    case "ready":
      draft.session(worker, { ready: true });
      silence.over(draft, worker);
      draft.retries.add(worker);
      break;
    case "working":
      if (session.activeTurn !== null && session.activeTurn !== id) finish(draft, worker, session.activeTurn, "unknown");
      draft.session(worker, { ready: false, activeTurn: id, activeSince: sequence });
      silence.begin(draft, worker);
      break;
    case "blocked":
      replaceBlocks(draft, worker, event.record);
      draft.session(worker, {
        ready: false, blocks: new Map(session.blocks).set(event.record, { on: event.on, eventId: id }),
      });
      silence.over(draft, worker);
      break;
    case "unblocked":
      replaceBlocks(draft, worker, event.record);
      draft.session(worker, { blocks: without(session.blocks, event.record) });
      // The turn goes on. An older onod's gap arrives as one for a block that nobody knows, and says nothing.
      if (session.blocks.size === 1 && session.blocks.has(event.record)) silence.begin(draft, worker);
      break;
    case "resting":
      // Unless a person's text is in the composer of one that was ready. That is told as stuck.
      if (session.silence !== null || !draft.next.refusals.has(worker)) silence.begin(draft, worker);
      break;
    // It was ready beside its background jobs. One has ended, and nobody has to prompt it.
    case "continued":
      draft.session(worker, { ready: false });
      silence.begin(draft, worker);
      break;
    case "turn_ended":
      finish(draft, worker, event.turn, event.outcome);
      // After a gap onod can close the main turn under an unpublished ID.
      if (session.activeTurn !== null && session.activeTurn !== event.turn) {
        finish(draft, worker, session.activeTurn, "unknown");
        draft.next.stops = turnIsOver(draft.next, worker, session.activeTurn, draft.now);
      }
      replaceBlocks(draft, worker, null);
      draft.session(worker, {
        ready: false,
        activeTurn: null,
        blocks: without(session.blocks, null),
        awaitingSubagents: typeof event.subagents === "number" && event.subagents > 0
          ? new Map(session.awaitingSubagents).set(event.turn, event.subagents) : session.awaitingSubagents,
      });
      draft.next.stops = turnIsOver(draft.next, worker, event.turn, draft.now);
      silence.over(draft, worker);
      break;
    case "subagents_ended":
      draft.session(worker, { awaitingSubagents: without(session.awaitingSubagents, event.turn) });
      break;
    case "ended":
      replaceBlocks(draft, worker, undefined);
      silence.over(draft, worker);
      break;
  }
  const turn = "turn" in event ? event.turn : session.activeTurn;
  const key = JSON.stringify([worker, turn]);
  const origin = draft.next.origins.get(key);
  const plain = event.type === "turn_ended" && event.outcome === "completed"
    && event.subagents === 0 && !event.asked;
  // Also for a turn that nobody is told of.
  const run = event.type !== "turn_ended" ? null : follow(draft, worker, id, event, origin !== undefined,
    event.turn === session.activeTurn ? session.activeSince : undefined);
  if (run && event.type === "turn_ended" && event.outcome === "errored" && !event.cause) {
    causes.remember(draft, worker, { turn: event.turn, eventId: id, run: run.id, ...(origin && { requestId: origin.requestId }) });
  }
  const heard = plain && origin?.quiet ? null : describe(event, worker, origin?.requestId);
  if (heard) {
    const counts = plain && (origin !== undefined || ![...draft.next.unplaced.values()]
      .some(o => o.key.session === worker && o.quiet));
    signal(draft, session, { ...heard, eventId: id, record: event.type === "blocked" ? event.record : null,
      plainTurn: plain ? turn : null, run, counts });
  }
  if (origin && (event.type === "subagents_ended" || (event.type === "turn_ended" && event.subagents === 0))) {
    draft.next.origins = without(draft.next.origins, key);
  }
  if (event.type === "ended") {
    end(draft, worker, event);
    eraseEnded(draft, worker);
  }
}

/** Remember the end of a turn that someone stopped or can still ask to stop. */
function turnIsOver(state: State, session: string, turn: string, now: number): State["stops"] {
  const known = state.stops.find(({ stop }) => stop.session === session && stop.turn === turn);
  const linked = [...state.submissions.values()].some(submission =>
    submission.status === "delivered" && submission.key.session === session && submission.turn === turn)
    || [...state.inFlight, ...state.unresolved].some(pending =>
      pending.key.session === session && pending.turn === turn);
  if (!known && !linked) return state.stops;
  return [
    ...state.stops.filter(other => other !== known),
    { stop: { session, turn }, requestedAt: known?.requestedAt ?? now, result: "already_over" },
  ];
}
