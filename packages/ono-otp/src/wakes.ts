// A wake is typed like a prompt, but only names signals. They wait in the mailbox until their reader has it.
import type { Run, State, Unresolved } from "./contract";
import { compose, type Item } from "#otp/compose";
import { recipient, sameTarget, type Draft, type Pending, type Queued, type Sent } from "#otp/draft";
import { isHeld, joined, openWindow } from "#otp/runs";
import { isOutcome, strike, unitsOf, waiting, withLines, type Unit } from "#otp/units";
import { besideSilence, isTrue, tell } from "#otp/waiting";

export type WakePending = Pending & { mail: Sent & { source: { type: "wake" } } };

export const isWake = (pending: Pending): pending is WakePending => pending.mail.source.type === "wake";

type Named = Pick<Unresolved, "message" | "session">;
const isFor = (key: Named) => (other: Named) => other.message === key.message && other.session === key.session;

/** Whether this wake tells its session anything that still waits for it. */
export const tellsItsReader = (state: State, { key, mail }: WakePending) =>
  waiting(state, mail.source.events).some(({ reader }) => reader === key.session);

// ─── What may be told ────────────────────────────────────────────────────────

/** In a wake that has no answer yet, or that a person decides about. What was typed must stay what is settled. */
function shown(state: State): ReadonlySet<string> {
  return new Set([...state.inFlight, ...state.unresolved].filter(isWake).flatMap(({ mail }) => mail.source.events));
}

/** In any wake whose answer can still settle it. What such a signal says must not change. */
export const namedIn = (state: State): ReadonlySet<string> =>
  new Set([...shown(state), ...state.past.flatMap(({ events }) => events)]);

/** What this session had in a wake that was given up on. */
const triedOn = (state: State, session: string): ReadonlySet<string> =>
  new Set(state.past.filter(other => other.session === session).flatMap(({ again }) => again));

/** Whoever deletes a worker knows that it is done. The delete can still fail until its session has ended. */
function isMoot(state: State, { worker, plainTurn }: Unit): boolean {
  const session = state.sessions.get(worker);
  return plainTurn !== null && (!session || session.archived);
}

/** A new wake with these signals, or null if none of them is worth one. */
export function assemble(draft: Draft, session: string, mails: readonly Queued[]): Sent | null {
  const { next } = draft;
  const undecided = new Set(next.unresolved.filter(isWake).filter(({ key }) => key.session === session)
    .flatMap(({ mail }) => mail.source.events));
  // The same event can wait for the role and for its holder by name. It is told once.
  const seen = new Set<string>();
  const items: Item[] = [];
  for (const unit of mails.flatMap(unitsOf)) {
    if (isMoot(next, unit) || !isTrue(next, unit.mail) || unit.events.some(id => undecided.has(id)) || unit.events.every(id => seen.has(id))) continue;
    for (const id of unit.events) seen.add(id);
    items.push({ ...unit, isHeld: isHeld(next, session, unit.mail) });
  }
  const tried = triedOn(next, session);
  const isAgain = ({ events }: Item) => events.some(id => tried.has(id));
  const [again, fresh] = [items.filter(isAgain), items.filter(item => !isAgain(item))].map(some => withWaits(draft, some));
  const wake = compose(again?.items ?? [], fresh?.items ?? []);
  const waits = new Set([...again?.waits ?? [], ...fresh?.waits ?? []]);
  return wake && {
    delivery: "followUp", message: draft.id("wake"), target: { session }, text: wake.text, createdAt: draft.now,
    source: { type: "wake", events: wake.events, workers: wake.workers, ...(wake.events.some(id => waits.has(id)) && { waits: true }) },
  };
}

/**
 * The notices about one worker's prompts are told as one. If the same wake says that the worker is silent, they go with
 * that. waits: the events whose words speak of prompts.
 */
function withWaits(draft: Draft, items: readonly Item[]): { items: readonly Item[]; waits: readonly string[] } {
  const about = (kind: Item["kind"], worker: string) => items.filter(item => item.kind === kind && item.worker === worker);
  const changed = new Map<Item, Item>();
  for (const worker of new Set(items.map(item => item.worker))) {
    const notices = about("waiting", worker);
    const silences = about("silent", worker);
    const [first] = notices;
    const beside = silences.length ? besideSilence(draft, worker) : null;
    if (beside !== null) {
      for (const item of silences) {
        changed.set(item, { ...item, events: eventsIn([item, ...notices]), detail: `${item.detail}. ${beside}` });
      }
    } else if (first) {
      const detail = tell(draft, worker, notices.map(({ mail }) => mail)) ?? first.detail;
      changed.set(first, { ...first, events: eventsIn(notices), detail });
    }
  }
  return {
    items: items.flatMap(item => changed.get(item) ?? (item.kind === "waiting" ? [] : [item])),
    waits: eventsIn([...changed.values()]),
  };
}

const eventsIn = (items: readonly Item[]) => items.flatMap(({ events }) => events);

// ─── Storing ─────────────────────────────────────────────────────────────────

/** A receipt strikes the completion of this turn, except in a wake that has been typed. */
export function strikeTurn(draft: Draft, session: string, worker: string, turn: string): void {
  const typed = shown(draft.next);
  strike(draft, ({ mail, worker: about, plainTurn, events }) => about === worker && plainTurn === turn
    && recipient(draft.next, mail.target) === session && !events.some(id => typed.has(id)));
}

/**
 * Add a signal to the last one about its worker: a completion to completions, or a failure to others of its run. Never
 * to one that a wake has named, since an answer to that wake can still settle it.
 */
export function merge(draft: Draft, mail: Queued): boolean {
  const { source } = mail;
  if (!isOutcome(source) || !source.lines || !source.supervision) return false;
  const last = draft.next.mailbox.findLast(other => other.source.type === "signal"
    && other.source.worker === source.worker && sameTarget(other.target, mail.target));
  if (!last || !isOutcome(last.source) || last.source.kind !== source.kind
    || last.source.supervision !== source.supervision || !last.source.lines) return false;
  const named = namedIn(draft.next);
  if (last.source.lines.some(({ eventId }) => named.has(eventId))) return false;
  const combined = source.kind === "completed" ? join(last, source.lines) : fold(last, source.lines, source.run);
  if (!combined) return false;
  draft.next.mailbox = draft.next.mailbox.map(other => other === last ? combined : other);
  return true;
}

type Lines = NonNullable<Extract<Queued["source"], { kind: "completed" | "failed" }>["lines"]>;

function join(last: Queued, lines: Lines): Queued | null {
  if (!isOutcome(last.source) || !last.source.lines) return null;
  const all = [...last.source.lines, ...lines];
  return all.length > 20 ? null : withLines(last, all);
}

function fold(last: Queued, lines: Lines, run: Run | undefined): Queued | null {
  const { source } = last;
  if (!isOutcome(source) || !source.run || !run) return null;
  if (source.run.id !== run.id || source.run.repeats === 0 || run.repeats === 0) return null;
  const causes = joined([...source.run.causes ?? [], ...run.causes ?? []]);
  const both: Run = {
    ...run, repeats: source.run.repeats + run.repeats, turns: [source.run.turns[0], run.turns[1]],
    ...(causes.length > 0 && { causes }),
  };
  return withLines({ ...last, source: { ...source, run: both } }, [...source.lines?.slice(0, 1) ?? [], ...lines.slice(-1)]);
}

// ─── Answers ─────────────────────────────────────────────────────────────────

/** The session has these. Those that are for somebody else by now go on waiting. */
function settle(draft: Draft, session: string, events: readonly string[]): void {
  const named = new Set(events);
  strike(draft, unit => {
    const isOver = recipient(draft.next, unit.mail.target) === session && unit.events.every(id => named.has(id));
    if (isOver) openWindow(draft, session, unit.mail);
    return isOver;
  });
}

const hasLeft = (state: State, events: readonly string[]) => waiting(state, events).length > 0;

/** What this wake named, if it is known. */
export function eventsOf(state: State, key: Unresolved): readonly string[] | undefined {
  return [...state.inFlight, ...state.unresolved].filter(isWake).find(({ key: other }) => isFor(key)(other))?.mail.source.events
    ?? state.past.find(isFor(key))?.events;
}

/** The agent took this wake, perhaps after onod had given up on it. */
export function told(draft: Draft, key: Unresolved, events: readonly string[]): void {
  const { next } = draft;
  const before = next.past.find(isFor(key));
  const all = [...new Set([...events, ...before?.events ?? []])];
  const undecided = next.unresolved.filter(isWake).filter(pending => hasLeft(next, pending.mail.source.events));
  settle(draft, key.session, all);
  next.inFlight = next.inFlight.filter(other => !isWake(other) || !isFor(key)(other.key));
  remember(draft, { ...key, events: all, again: before?.again ?? [], taken: true });
  // Nobody has to decide any more about a wake whose last signals this has settled.
  next.unresolved = next.unresolved.filter(pending => {
    if (!isWake(pending)) return true;
    const isThis = isFor(key)(pending.key);
    if (!isThis && (!undecided.includes(pending) || hasLeft(next, pending.mail.source.events))) return true;
    if (pending.key.attempt !== key.attempt) draft.settle(pending.key, "release");
    return false;
  });
}

function remember(draft: Draft, { message, session, events, again, taken }: State["past"][number]): void {
  const others = draft.next.past.filter(other => other.message !== message || other.session !== session);
  if (others.length === draft.next.past.length && !hasLeft(draft.next, events)) return;
  draft.next.past = hasLeft(draft.next, events) ? [...others, { message, session, events, again, taken }] : others;
}

/**
 * onod could not confirm it, or it is too old to ask about. Its signals are told once more, in a wake of their own. If
 * that is given up on too, a person decides about it. onod is not told to release it before, or a later `read` would
 * not free the tab.
 */
export function giveUp(draft: Draft, pending: WakePending): void {
  const { key, mail } = pending;
  const mine = waiting(draft.next, mail.source.events)
    .filter(({ reader }) => reader === key.session).flatMap(({ unit }) => unit.events);
  const tried = triedOn(draft.next, key.session);
  const before = draft.next.past.find(isFor(key));
  remember(draft, {
    ...key, events: [...new Set([...before?.events ?? [], ...mail.source.events])],
    again: [...new Set([...before?.again ?? [], ...mine])], taken: false,
  });
  if (mine.some(id => tried.has(id))) draft.next.unresolved = [...draft.next.unresolved, withEvents(pending, mine)];
  else draft.settle(key, "release");
}

/**
 * onod typed nothing, and by the time it would, prompts that this speaks of can have gone in. Asked again before that, it
 * can have typed it after all, so a late answer still counts.
 */
export function writeAnew(draft: Draft, { key, mail }: WakePending): void {
  const before = draft.next.past.find(isFor(key));
  draft.next.inFlight = draft.next.inFlight.filter(other => !isWake(other) || !isFor(key)(other.key));
  remember(draft, { ...key, events: mail.source.events, again: before?.again ?? [], taken: before?.taken ?? false });
}

const withEvents = (pending: WakePending, events: readonly string[]): Pending =>
  ({ ...pending, mail: { ...pending.mail, source: { ...pending.mail.source, events } } });

/** As if this session had never been told. A late prompt still counts. */
function untell(draft: Draft, session: string, events: readonly string[]): void {
  draft.next.past = draft.next.past.map(other => other.session !== session ? other
    : { ...other, again: other.again.filter(id => !events.includes(id)) });
}

// ─── A person's decisions, and handovers ─────────────────────────────────────

export function read(draft: Draft, { key, mail }: WakePending): void {
  settle(draft, key.session, mail.source.events);
}

export function release(draft: Draft, { key, mail }: WakePending): void {
  untell(draft, key.session, mail.source.events);
}

/** The same message and text as a new attempt, which waits for the tab. seen lets onod refuse it if a turn has come since. */
export function resend(draft: Draft, { key, mail }: WakePending, seen: number | undefined): void {
  const { session, message } = key;
  draft.next.inFlight = [...draft.next.inFlight, {
    mail: seen === undefined ? mail : { ...mail, seen: { session, sequence: seen } },
    key: { message, session, attempt: draft.id("attempt") }, startedAt: draft.now, turn: null, outcome: null,
    sequence: draft.next.sessions.get(session)?.sequence ?? 0,
  }];
}

/**
 * Signals that have another reader now are no longer part of a decision. True if nothing is left of it. One whose
 * signals are only over stays: the person's `read` still frees the tab.
 */
export function moveOn(draft: Draft, pending: WakePending): boolean {
  const { key, mail } = pending;
  if (recipient(draft.next, { session: key.session }) === null) return true;
  const left = waiting(draft.next, mail.source.events);
  const moved = left.filter(({ reader }) => reader !== key.session).flatMap(({ unit }) => unit.events);
  if (!moved.length) return false;
  untell(draft, key.session, moved);
  const mine = left.filter(({ reader }) => reader === key.session).flatMap(({ unit }) => unit.events);
  draft.next.unresolved = draft.next.unresolved.map(other => other === pending ? withEvents(pending, mine) : other);
  return mine.length === 0;
}

// ─── Upkeep ──────────────────────────────────────────────────────────────────

/** Before anything is sent: what follows from who reads what now, and from sessions that are gone. */
export function tidy(draft: Draft): void {
  const { next } = draft;
  // A session that got its role back has these already.
  for (const { session, events } of next.past.filter(({ taken }) => taken)) settle(draft, session, events);
  const typed = shown(next);
  strike(draft, unit => isMoot(next, unit) && next.sessions.get(unit.worker)?.ended !== null && !unit.events.some(id => typed.has(id)));
  if (next.inFlight.some(isWake)) {
    next.inFlight = next.inFlight.filter(pending => !isWake(pending) || hasLeft(next, pending.mail.source.events));
  }
  if (next.past.length) {
    next.past = next.past.filter(({ session, events }) =>
      recipient(next, { session }) !== null && hasLeft(next, events));
  }
}
