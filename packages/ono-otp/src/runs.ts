import type { FailureCause, Lifecycle, Run, State } from "./contract";
import { without, type Draft, type Queued } from "#otp/draft";
import { turnName } from "#otp/signals";

/** How long a reader that was told of a failure is not woken for the next ones of the same run. */
export const WINDOW = 15 * 60_000;

type TurnEnded = Extract<Lifecycle, { type: "turn_ended" }>;

// ─── Prompts that a turn may have taken ──────────────────────────────────────

/** From the first time that an attempt is sent. This is not `unplaced`, which only a link clears. */
export function doubt(draft: Draft, attempt: string, session: string): void {
  if (draft.next.doubts.has(attempt)) return;
  const sequence = draft.next.sessions.get(session)?.sequence ?? 0;
  draft.next.doubts = new Map(draft.next.doubts).set(attempt, { session, sequence });
}

/** Nothing was typed, or a link has named its turn. */
export function settleDoubt(draft: Draft, attempt: string): void {
  if (draft.next.doubts.has(attempt)) draft.next.doubts = without(draft.next.doubts, attempt);
}

// ─── Runs of failures ────────────────────────────────────────────────────────

/**
 * Which run this failure belongs to, or null if the turn completed, which ends one. Somebody waits for a turn that
 * took a prompt, or may have, so that one begins a run. began is the sequence number of the turn's first event.
 */
export function follow(
  draft: Draft, worker: string, id: string, event: TurnEnded, isPrompted: boolean, began: number | undefined,
): Run | null {
  const { doubts, runs } = draft.next;
  const mayBePrompted = isPrompted || [...doubts.values()].some(({ session }) => session === worker);
  // A turn that began after an attempt has taken it, if any turn has.
  const isOver = ({ session, sequence }: { session: string; sequence: number }) =>
    session === worker && began !== undefined && sequence < began;
  if ([...doubts.values()].some(isOver)) {
    draft.next.doubts = new Map([...doubts].filter(([, other]) => !isOver(other)));
  }
  const { outcome } = event;
  if (outcome === "completed") {
    if (runs.has(worker)) draft.next.runs = without(runs, worker);
    return null;
  }
  const last = runs.get(worker);
  const isRepeat = last?.outcome === outcome && !mayBePrompted;
  const run = isRepeat ? last : { id, outcome };
  if (!isRepeat) draft.next.runs = new Map(runs).set(worker, run);
  const turn = turnName(event.turn, worker);
  return {
    id: run.id, outcome, repeats: isRepeat ? 1 : 0, turns: [turn, turn],
    ...(outcome === "errored" && event.cause && { causes: [event.cause] }),
  };
}

/** One of each kind, with its latest time. */
export function joined(causes: readonly FailureCause[]): readonly FailureCause[] {
  const kinds = new Map<FailureCause["type"], FailureCause>();
  const until = (cause: FailureCause | undefined) => cause?.type === "usage_limit" ? cause.resets_at ?? 0 : 0;
  for (const cause of causes) {
    const known = kinds.get(cause.type);
    if (!known || until(cause) > until(known)) kinds.set(cause.type, cause);
  }
  return [...kinds.values()];
}

export function endRuns(draft: Draft, session: string): void {
  draft.next.runs = without(draft.next.runs, session);
  draft.next.doubts = new Map([...draft.next.doubts].filter(([, other]) => other.session !== session));
}

// ─── Windows ─────────────────────────────────────────────────────────────────

const windowKey = (reader: string, worker: string, run: string) => JSON.stringify([reader, worker, run]);

/** A failure without a cause was told as "failed with an error", which is what "other" says. */
const UNEXPLAINED: readonly FailureCause["type"][] = ["other"];

/**
 * The reader has been told of a failure. Until the window ends, others of its run come along but wake nobody, unless
 * they have a cause of another kind than all that it was told.
 */
export function openWindow(draft: Draft, reader: string, { source }: Queued): void {
  if (source.type !== "signal" || source.kind !== "failed" || !source.run) return;
  const { worker, run: { id: run, causes } } = source;
  const key = windowKey(reader, worker, run);
  const open = draft.next.windows.get(key);
  const before = open && open.until > draft.now ? open.told ?? UNEXPLAINED : [];
  const kinds = causes?.length ? causes.map(({ type }) => type) : UNEXPLAINED;
  draft.next.windows = new Map(draft.next.windows).set(key,
    { reader, worker, run, until: draft.now + WINDOW, told: [...new Set([...before, ...kinds])] });
}

/** The first failure of a run never is. A late cause is not a first failure, though it repeats none. */
export function isHeld(state: State, reader: string, { source }: Queued): boolean {
  if (source.type !== "signal" || source.kind !== "failed" || !source.run) return false;
  const { id, repeats, isLate = false, causes = [] } = source.run;
  const window = state.windows.get(windowKey(reader, source.worker, id));
  if (!window || !(isLate || repeats > 0)) return false;
  const { told = UNEXPLAINED } = window;
  // Of folded failures one in the middle can have the news.
  return causes.every(({ type }) => told.includes(type));
}

export function closeWindows(draft: Draft): void {
  const { windows } = draft.next;
  if ([...windows.values()].some(({ until }) => until <= draft.now)) {
    draft.next.windows = new Map([...windows].filter(([, { until }]) => until > draft.now));
  }
}
