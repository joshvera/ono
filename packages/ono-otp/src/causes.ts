// Why a turn failed, if onod finds out only after it has told of the failure (RFD 0008).
import type { FailureCause, Lifecycle, Run, Session } from "./contract";
import { recipient, sameTarget, type Draft, type Queued } from "#otp/draft";
import { store } from "#otp/roles";
import { joined } from "#otp/runs";
import { describe, failure, turnName } from "#otp/signals";
import { isOutcome, withLines } from "#otp/units";
import { namedIn } from "#otp/wakes";

type Explained = Extract<Lifecycle, { type: "failure_explained" }>;

/** The next turn, or the end of the session: a cause that comes now is for nothing. */
export function forget(draft: Draft, worker: string): void {
  if (draft.next.sessions.get(worker)?.unexplained) draft.session(worker, { unexplained: null });
}

/** Remembers a failure without a cause. Once a wake is confirmed, nothing else tells that there was one. */
export function remember(draft: Draft, worker: string, unexplained: NonNullable<Session["unexplained"]>): void {
  draft.session(worker, { unexplained });
}

/** Each supervisor hears of it once: in the signal of the failure if nobody can have read that yet, or in another one. */
export function explain(draft: Draft, worker: Session, id: string, event: Explained): void {
  const { unexplained } = worker;
  if (unexplained?.turn !== event.turn) return;
  const { eventId, run, requestId } = unexplained;
  const { cause } = event;
  forget(draft, worker.id);
  const words = failure(event.turn, worker.id, requestId, cause);
  const changed = complete(draft, eventId, words, cause);
  const late = describe(event, worker.id, requestId);
  if (!late) return;
  const readers = new Set(changed.map(({ target }) => recipient(draft.next, target)).filter(reader => reader !== null));
  const ids = new Set(changed.map(({ source }) => isOutcome(source) ? source.supervision : undefined));
  const others = [...draft.next.supervisions.values()].filter(({ id: supervision, worker: about, on, target }) => {
    const reader = recipient(draft.next, target);
    // After its supervisor has ended, a signal waits for the role under the ID of the supervision that is gone.
    return about === worker.id && (on ?? ["failed"]).includes("failed") && !ids.has(supervision)
      && !changed.some(mail => sameTarget(mail.target, target))
      && !(reader !== null && readers.has(reader));
  });
  const turn = turnName(event.turn, worker.id);
  const itself: Run = { id: run, outcome: "errored", repeats: 0, turns: [turn, turn], causes: [cause], isLate: true };
  store(draft, worker, { ...late, eventId: id, record: null, plainTurn: null, run: itself, counts: false }, others);
}

/** Adds the cause to every signal of this failure that no wake has named, and returns those. */
function complete(draft: Draft, eventId: string, detail: string, cause: FailureCause): readonly Queued[] {
  if (namedIn(draft.next).has(eventId)) return [];
  const changed: Queued[] = [];
  draft.next.mailbox = draft.next.mailbox.map(mail => {
    const { source } = mail;
    if (!isOutcome(source) || !source.lines?.some(line => line.eventId === eventId)) return mail;
    const { run } = source;
    const explained = run ? { ...source, run: { ...run, causes: joined([...run.causes ?? [], cause]) } } : source;
    const next = withLines({ ...mail, source: explained },
      source.lines.map(line => line.eventId === eventId ? { ...line, detail } : line));
    changed.push(next);
    return next;
  });
  return changed;
}
