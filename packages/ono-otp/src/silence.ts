// A worker that is in a turn and has given no event for long (RFD 0005, section 1), nor written to its transcript
// (RFD 0009). That is a fact about what was heard: a long job can look the same as a hang.
import type { HostReport, Session, State, Supervision } from "./contract";
import { recipient, sameTarget, type Draft } from "#otp/draft";
import { forget } from "#otp/mailbox";
import { sessionStatus, SILENT_AFTER_MINUTES } from "#otp/queries";
import { store } from "#otp/roles";
import { busy, silent } from "#otp/signals";

const MINUTE = 60_000;
/** After a reconnect, so that onod can send what it has logged. */
const LOG_WAIT = MINUTE;
/** An agent in a loop writes all the time. After this long without an event it is reported all the same. */
const LONGEST = 180 * MINUTE;

// ─── The clock ───────────────────────────────────────────────────────────────

/** Nobody has to hear of it any more. A worker that is being deleted is not reported, but its clock runs on: that can fail. */
export function withdraw(draft: Draft, worker: string): void {
  for (const { message, source } of draft.next.mailbox) {
    if (source.type === "signal" && source.kind === "silent" && source.worker === worker) forget(draft, message);
  }
}

/** What was said about the silence before is over, whatever comes now. */
function set(draft: Draft, worker: string, silence: NonNullable<Session["silence"]> | null): void {
  withdraw(draft, worker);
  draft.session(worker, { silence });
}

/**
 * The worker has just done something. If it is not in a turn, there is nothing to wait for. While a delete is on its way,
 * it may be: that can still fail.
 */
export function begin(draft: Draft, worker: string): void {
  const session = draft.next.sessions.get(worker);
  if (!session) return;
  const isInTurn = sessionStatus({ ...session, archived: false }) === "working";
  set(draft, worker, isInTurn ? { since: draft.now, notBefore: draft.now } : null);
}

/** The same, if it was not known to be at rest. Whatever has shut its gate since then does not mean that it works. */
export function renew(draft: Draft, worker: string): void {
  if (draft.next.sessions.get(worker)?.silence !== null) begin(draft, worker);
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

const lastSign = ({ since, written }: NonNullable<Session["silence"]>) => Math.max(since, written ?? since);

/**
 * Only puts the report off. The silence stays the same one, so whoever was told of it is not told again. onod says how
 * long ago it was, since the report can come late and its clock can be wrong.
 */
export function wrote(draft: Draft, { host, sessions }: Extract<HostReport, { type: "activity" }>): void {
  for (const { session: id, quietSeconds } of sessions) {
    const session = draft.next.sessions.get(id);
    if (session?.host !== host || !session.silence) continue;
    const written = draft.now - quietSeconds * 1000;
    if (written > lastSign(session.silence)) draft.session(id, { silence: { ...session.silence, written } });
  }
}

// ─── Who is to be told ───────────────────────────────────────────────────────

/** In milliseconds, or null for never. */
function limitOf(state: State, { assignment: { projectId } }: Session): number | null {
  const own = projectId === null ? undefined : state.projects.get(projectId)?.silentAfterMinutes;
  const limit = own === undefined ? SILENT_AFTER_MINUTES : own;
  return limit === null ? null : limit * MINUTE;
}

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
  const limit = limitOf(state, session);
  if (limit === null) return null;
  return Math.max(Math.min(lastSign(session.silence) + limit, since + Math.max(limit, LONGEST)), notBefore);
}

/**
 * On an alarm. Every supervision that is due counts as told, also one whose reader has the message already. Returns the
 * workers that their project's role hears of.
 */
export function report(draft: Draft): ReadonlySet<string> {
  const told = new Set<string>();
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
    const minutesFrom = (at: number) => Math.floor((draft.now - at) / MINUTE);
    const last = lastSign(worker.silence);
    // From 3 hours on the limit is reached first, and one write at the start would make a hang look busy.
    const limit = limitOf(draft.next, worker) ?? 0;
    const quiet = limit < LONGEST ? limit : SILENT_AFTER_MINUTES * MINUTE;
    const isQuiet = draft.now >= last + quiet;
    const detail = isQuiet ? silent(worker.activeTurn, id, minutesFrom(last), request)
      : busy(worker.activeTurn, id, minutesFrom(since), request);
    store(draft, worker, {
      kind: "silent", eventId: `${id}.silent.${since}`, detail,
      record: null, plainTurn: null, run: null, counts: false,
    }, mine);
    draft.next.supervisions = new Map([...draft.next.supervisions].map(([key, supervision]) =>
      [key, mine.includes(supervision) ? { ...supervision, toldSilence: since } : supervision]));
    const { projectId } = worker.assignment;
    if (projectId !== null && mine.some(({ target }) => sameTarget(target, { orchestratorOf: projectId }))) told.add(id);
  }
  return told;
}
