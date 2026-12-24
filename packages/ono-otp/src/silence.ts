// A worker that is in a turn and has given no event for long (RFD 0005, section 1). That is a fact about its events: a
// long job looks the same as a hang.
import type { Session, State, Supervision } from "./contract";
import { recipient, type Draft } from "#otp/draft";
import { forget } from "#otp/mailbox";
import { sessionStatus, SILENT_AFTER_MINUTES } from "#otp/queries";
import { store } from "#otp/roles";
import { silent } from "#otp/signals";

const MINUTE = 60_000;
/** After a reconnect, so that onod can send what it has logged. */
const LOG_WAIT = MINUTE;

// ─── The clock ───────────────────────────────────────────────────────────────

/** What was said about the silence before is over, whatever comes now. */
function set(draft: Draft, worker: string, silence: NonNullable<Session["silence"]> | null): void {
  for (const { message, source } of draft.next.mailbox) {
    if (source.type === "signal" && source.kind === "silent" && source.worker === worker) forget(draft, message);
  }
  draft.session(worker, { silence });
}

/** The worker has just done something. If it is not in a turn, there is nothing to wait for. */
export function begin(draft: Draft, worker: string): void {
  const session = draft.next.sessions.get(worker);
  if (!session) return;
  set(draft, worker, sessionStatus(session) === "working" ? { since: draft.now, notBefore: draft.now } : null);
}

/** Not the same as looking at the status: the next delivery shuts the gate, and a turn that is long over shows again. */
export function over(draft: Draft, worker: string): void {
  if (draft.next.sessions.get(worker)?.silence !== null) set(draft, worker, null);
}

/** A connection that breaks often must not hide a hang, so only the report waits. */
export function reconnect(draft: Draft, { id, silence }: Session): void {
  // From before there was one. If it is null, the turn that is still open here is over.
  if (silence === undefined) begin(draft, id);
  else if (silence) draft.session(id, { silence: { ...silence, notBefore: draft.now + LOG_WAIT } });
}

// ─── Who is to be told ───────────────────────────────────────────────────────

/**
 * When this supervision is to hear of its worker's silence, or null. An orchestrator does not supervise itself, and that
 * must not ask for an alarm either: nothing would be done, and it would come again at once.
 */
export function dueAt(state: State, { worker, target, on, toldSilence }: Supervision): number | null {
  const session = state.sessions.get(worker);
  if (!session?.silence || (on && !on.includes("silent"))) return null;
  const { since, notBefore } = session.silence;
  if (toldSilence === since || sessionStatus(session) !== "working") return null;
  if (state.hosts.get(session.host)?.online !== true || recipient(state, target) === worker) return null;
  const { projectId } = session.assignment;
  const own = projectId === null ? undefined : state.projects.get(projectId)?.silentAfterMinutes;
  const limit = own === undefined ? SILENT_AFTER_MINUTES : own;
  return limit === null ? null : Math.max(since + limit * MINUTE, notBefore);
}

/** On an alarm. Every supervision that is due counts as told, also one whose reader has the message already. */
export function report(draft: Draft): void {
  const due = [...draft.next.supervisions.values()].filter(supervision => {
    const at = dueAt(draft.next, supervision);
    return at !== null && at <= draft.now;
  });
  for (const id of new Set(due.map(({ worker }) => worker))) {
    const worker = draft.next.sessions.get(id);
    if (!worker?.silence || worker.activeTurn === null) continue;
    const { since } = worker.silence;
    const mine = due.filter(supervision => supervision.worker === id);
    const request = draft.next.origins.get(JSON.stringify([id, worker.activeTurn]))?.requestId;
    const minutes = Math.floor((draft.now - since) / MINUTE);
    store(draft, worker, {
      kind: "silent", eventId: `${id}.silent.${since}`, detail: silent(worker.activeTurn, id, minutes, request),
      record: null, plainTurn: null, run: null, counts: false,
    }, mine);
    draft.next.supervisions = new Map([...draft.next.supervisions].map(([key, supervision]) =>
      [key, mine.includes(supervision) ? { ...supervision, toldSilence: since } : supervision]));
  }
}
