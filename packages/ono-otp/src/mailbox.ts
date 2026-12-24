import { linkedOutcome } from "#otp/outcomes";
import type { SignalLine, SettleAction, State, Unresolved } from "./contract";
import {
  DAY, recipient, sameKey, sameTarget,
  type Draft, type Mail, type Pending, type Queued,
} from "#otp/draft";

const RETAIN = 7 * DAY;
// onod answers a new paste with Busy(typing) and pushes nothing if it gives up. Unless it has to wait
// for the agent, it has given up or been confirmed within two such times.
const TYPING = 11_000;

export const isCurrent = (state: State, pending: Pending) =>
  recipient(state, pending.mail.target) === pending.key.session;

/** Settle a message for good, with the turn of this attempt if any link named it. */
function delivered(draft: Draft, pending: Pending, turn: string | null): void {
  const { mail, key } = pending;
  forget(draft, key.message);
  const link = pending.turn ?? turn;
  const outcome = pending.outcome ?? (link === null ? null : linkedOutcome(draft.next, key, link));
  draft.submission(mail, { status: "delivered", key, turn: link, outcome });
}

/** Forget a message and every attempt at it. Late answers then match nothing. */
export function forget(draft: Draft, message: string): void {
  draft.next.mailbox = draft.next.mailbox.filter(mail => mail.message !== message);
  draft.next.inFlight = draft.next.inFlight.filter(({ key }) => key.message !== message);
}

/** A later event about the same record replaces a waiting block. Outcomes are never merged away. */
export function replaceBlocks(draft: Draft, worker: string, record: string | null | undefined): void {
  for (const { message, source } of draft.next.mailbox) {
    if (source.type !== "signal" || source.kind !== "blocked" || source.worker !== worker) continue;
    if (record === undefined || source.record === record) forget(draft, message);
  }
}

function isReplaced(state: State, { source }: Mail): boolean {
  if (source.type !== "signal" || source.kind !== "blocked") return false;
  return state.sessions.get(source.worker)?.blocks.get(source.record)?.eventId !== source.eventId;
}

function isAboutItsReader(state: State, { source, target }: Mail): boolean {
  return source.type === "signal" && "orchestratorOf" in target
    && recipient(state, target) === source.worker;
}

function frozen(state: State, message: string): boolean {
  return [...state.inFlight, ...state.unresolved].some(p => p.key.message === message);
}

// Keep the original label and supervision, even if the worker was renamed or erased.
function withLines(mail: Queued, lines: readonly SignalLine[]): Queued {
  const { source } = mail;
  const first = lines[0];
  if (!first || source.type !== "signal" || source.kind !== "completed") return mail;
  const text = mail.text.slice(0, mail.text.indexOf("\n") + 1)
    + lines.map(l => l.detail).join("\n") + mail.text.slice(mail.text.lastIndexOf("\n"));
  return { ...mail, text, source: { ...source, eventId: first.eventId, lines } };
}

export function receive(draft: Draft, session: string, record: string): void {
  const state = draft.next;
  const issued = state.records.get(record);
  if (!issued || issued.expiresAt <= draft.now) return;
  state.mailbox = state.mailbox.flatMap(mail => {
    const { source } = mail;
    if (source.type !== "signal" || source.worker !== issued.worker || source.kind !== "completed"
      || !source.lines || recipient(state, mail.target) !== session || frozen(state, mail.message)) return [mail];
    const kept = source.lines.filter(l => l.plainTurn !== issued.turn);
    if (kept.length === source.lines.length) return [mail];
    return kept.length ? [withLines(mail, kept)] : [];
  });
}

function merge(draft: Draft, mail: Queued): boolean {
  const { source } = mail;
  if (source.type !== "signal" || source.kind !== "completed" || !source.lines || !source.supervision) return false;
  const last = draft.next.mailbox.findLast(other => other.source.type === "signal"
    && other.source.worker === source.worker && sameTarget(other.target, mail.target));
  if (!last || last.source.type !== "signal" || last.source.kind !== "completed"
    || last.source.supervision !== source.supervision || !last.source.lines
    || last.source.lines.length + source.lines.length > 20 || frozen(draft.next, last.message)) return false;
  const combined = withLines(last, [...last.source.lines, ...source.lines]);
  draft.next.mailbox = draft.next.mailbox.map(other => other === last ? combined : other);
  return true;
}

function retain(draft: Draft, mail: Mail): void {
  draft.next.retained = [...draft.next.retained, { mail, expiresAt: draft.now + RETAIN }];
}

/**
 * Put mail where its target can take it: the mailbox, or for 7 days on the shelf.
 * False if nobody should get it: an orchestrator does not supervise itself, or each of its turns
 * would prompt the next, and a replaced block is old news.
 */
export function place(draft: Draft, mail: Mail, fresh = false): boolean {
  let { target } = mail;
  if ("session" in target && recipient(draft.next, target) === null) {
    const project = draft.next.sessions.get(target.session)?.assignment.projectId;
    if (mail.source.type !== "signal" || !project) {
      retain(draft, mail);
      return true;
    }
    target = { orchestratorOf: project };
  }
  let queued: Queued = { ...mail, target, delivery: mail.delivery === "turn" ? "followUp" : mail.delivery };
  if (isReplaced(draft.next, queued) || isAboutItsReader(draft.next, queued)) return false;
  const { source } = queued;
  if (source.type === "signal") {
    const seen = new Set<string>();
    for (const other of draft.next.mailbox) {
      const s = other.source;
      if (s.type !== "signal" || !sameTarget(other.target, target)) continue;
      if (s.kind === "completed" && s.lines) for (const line of s.lines) seen.add(line.eventId);
      else seen.add(s.eventId);
    }
    if (source.kind === "completed" && source.lines) {
      const kept = source.lines.filter(l => !seen.has(l.eventId));
      if (!kept.length) return false;
      if (kept.length !== source.lines.length && !frozen(draft.next, mail.message)) queued = withLines(queued, kept);
    } else if (seen.has(source.eventId)) return false;
    if (fresh && merge(draft, queued)) return true;
  }
  // A returning message goes back to its place by age. An interrupt goes ahead of its session's mail.
  const later = draft.next.mailbox.findIndex(other => other.delivery !== "interrupt"
    && (queued.delivery === "interrupt" ? sameTarget(other.target, target) : other.createdAt > queued.createdAt));
  const at = later < 0 ? draft.next.mailbox.length : later;
  draft.next.mailbox = [...draft.next.mailbox.slice(0, at), queued, ...draft.next.mailbox.slice(at)];
  draft.submission(queued, { status: "queued" });
  return true;
}

export function isFull(draft: Draft, target: Mail["target"]): boolean {
  return draft.next.mailbox.filter(mail => sameTarget(mail.target, target)).length >= draft.mailboxLimit;
}

export function dropOwnMail(draft: Draft): void {
  for (const mail of draft.next.mailbox) {
    if (isAboutItsReader(draft.next, mail)) forget(draft, mail.message);
  }
}

// ─── Answers ─────────────────────────────────────────────────────────────────

function confirm(draft: Draft, key: Unresolved): void {
  if (!draft.next.pendingConfirmations.some(other => sameKey(other, key))) {
    draft.next.pendingConfirmations = [...draft.next.pendingConfirmations, key];
  }
  draft.send(key.session, { type: "confirm", key });
}

/** The agent took this attempt. turn is null until a link names it. */
export function taken(draft: Draft, key: Unresolved, turn: string | null): void {
  confirm(draft, key);
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (!pending) {
    takenLate(draft, key, turn);
    return;
  }
  // After a handover the new orchestrator has not seen it. The attempt stays, so that if the role
  // returns before anyone else takes the message, onod answers from its receipt.
  if (!isCurrent(draft.next, pending)) {
    // The link waits on its attempt, and counts only if that attempt delivers the message.
    if (turn !== null && pending.turn === null && pending.mail.source.type === "prompt") {
      const linked: Pending = { ...pending, turn, outcome: linkedOutcome(draft.next, key, turn) };
      draft.next.inFlight = draft.next.inFlight.map(other => other === pending ? linked : other);
    }
    return;
  }
  delivered(draft, pending, turn);
}

/**
 * onod had given up on this attempt before its prompt came. The message is delivered, whether a person
 * still has to decide about it, it waits, or a newer attempt is out. onod reports that one as
 * abandoned, and it is then released, since nothing waits for it any more. A message that has gone to
 * another session stays there: that one has not seen it.
 */
function takenLate(draft: Draft, key: Unresolved, turn: string | null): void {
  const { unresolved, inFlight, mailbox } = draft.next;
  const isIt = (pending: Pending) => pending.key.message === key.message;
  const asked = unresolved.find(isIt);
  const mail = asked?.mail ?? mailbox.find(({ message }) => message === key.message) ?? inFlight.find(isIt)?.mail;
  if (!mail || recipient(draft.next, mail.target) !== key.session) return;
  draft.next.unresolved = unresolved.filter(other => other !== asked);
  if (asked && !sameKey(asked.key, key)) sendSettle(draft, asked.key, "release");
  const known = asked && sameKey(asked.key, key) ? asked : null;
  delivered(draft, { mail, key, startedAt: draft.now, turn: known?.turn ?? null, outcome: known?.outcome ?? null }, turn);
}

function sendSettle(draft: Draft, key: Unresolved, action: SettleAction): void {
  const settle = { ...key, action };
  draft.next.pendingSettles = [...draft.next.pendingSettles.filter(other => !sameKey(other, key)), settle];
  draft.send(key.session, { type: "settle", settle });
}

/** onod abandoned this attempt, or it is too old to ask about. Only a person or a handover decides. */
export function abandoned(draft: Draft, key: Unresolved): void {
  if (draft.next.unresolved.some(other => sameKey(other.key, key))) return;
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (pending) draft.next.inFlight = draft.next.inFlight.filter(other => other !== pending);
  if (!pending || !isCurrent(draft.next, pending)) {
    if (!draft.next.pendingSettles.some(other => sameKey(other, key))) sendSettle(draft, key, "release");
    return;
  }
  draft.next.mailbox = draft.next.mailbox.filter(mail => mail.message !== key.message);
  draft.next.unresolved = [...draft.next.unresolved, pending];
  draft.submission(pending.mail, { status: "unconfirmed", key });
}

/**
 * Moves the message. The tab stays closed until onod reports its gate open. `seen` is what the person was
 * shown. Without one, what an earlier decision was based on still counts.
 */
export function resolve(draft: Draft, pending: Pending, action: SettleAction, seen?: number): void {
  const { key } = pending;
  const mail = seen === undefined ? pending.mail
    : { ...pending.mail, seen: { session: key.session, sequence: seen } };
  draft.next.unresolved = draft.next.unresolved.filter(other => other !== pending);
  sendSettle(draft, key, action);
  if (action === "read") {
    delivered(draft, pending, null);
    return;
  }
  if (!place(draft, mail)) forget(draft, key.message);
}

/** A message whose session ended or lost the role goes to whoever is its target now. */
export function releaseMisdirected(draft: Draft): void {
  for (const pending of draft.next.unresolved) {
    if (!isCurrent(draft.next, pending)) resolve(draft, pending, "release");
  }
}

export function busy(draft: Draft, key: Unresolved, stillTyping: boolean): Pending | undefined {
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (!pending) return undefined;
  const { typingSince = draft.now, ...rest } = pending;
  // If nothing was typed, the attempt is as good as new.
  const now: Pending = stillTyping ? { ...rest, typingSince }
    : { ...rest, startedAt: draft.now, sequence: draft.next.sessions.get(key.session)?.sequence ?? 0 };
  draft.next.inFlight = draft.next.inFlight.map(other => other === pending ? now : other);
  if (stillTyping) draft.wakeAt = draft.now + TYPING;
  return now;
}

// ─── Dispatch ────────────────────────────────────────────────────────────────

const expired = (draft: Draft, { startedAt }: Pending) => startedAt + DAY <= draft.now;

/** Deliver once. Without a final answer the same attempt is repeated. */
export function deliver(draft: Draft, mail: Mail, session: string): void {
  let pending = draft.next.inFlight.find(({ key }) => key.message === mail.message && key.session === session);
  if (!pending) {
    pending = {
      mail, turn: null, outcome: null, key: { message: mail.message, session, attempt: draft.id("attempt") }, startedAt: draft.now,
      sequence: draft.next.sessions.get(session)?.sequence ?? 0,
    };
    draft.next.inFlight = [...draft.next.inFlight, pending];
    // A lost reply, Busy or a human settlement says nothing about a later link.
    if (mail.source.type === "prompt") {
      const { key } = pending;
      draft.next.unplaced = new Map(draft.next.unplaced).set(key.attempt, {
        key, requestId: mail.source.requestId, quiet: mail.source.quiet ?? false,
      });
    }
  }
  draft.session(session, { ready: false });
  const seen = mail.seen?.session === session && draft.knows(session, "recovery") ? { seen: mail.seen.sequence } : {};
  draft.send(session, { type: "deliver", delivery: { ...pending.key, text: mail.text, ...seen } });
}

const interruptsFirst = (a: Mail, b: Mail) =>
  Number(b.delivery === "interrupt") - Number(a.delivery === "interrupt");

/** Give every ready session its next message, then ask again about attempts without an answer. */
export function dispatch(draft: Draft): void {
  for (const pending of draft.next.inFlight) {
    if (expired(draft, pending) && isCurrent(draft.next, pending)) abandoned(draft, pending.key);
  }
  const waiting = [...draft.next.mailbox].sort(interruptsFirst);
  const sent = new Set<string>();
  for (const mail of waiting) {
    const session = recipient(draft.next, mail.target);
    if (session === null || !draft.next.sessions.get(session)?.ready || !draft.online(session)) continue;
    deliver(draft, mail, session);
    sent.add(mail.message);
  }
  const unanswered = draft.next.inFlight
    .filter(pending => draft.retries.has(pending.key.session) && isCurrent(draft.next, pending))
    .filter(({ key }) => draft.online(key.session) && !sent.has(key.message))
    // A message being settled by a person is not asked about.
    .filter(({ key }) => !draft.next.unresolved.some(other => other.key.message === key.message))
    .sort((a, b) => interruptsFirst(a.mail, b.mail));
  for (const { mail, key } of unanswered) deliver(draft, mail, key.session);
}

function deadline(state: State): number | null {
  const times = [
    ...state.inFlight.filter(pending => isCurrent(state, pending)).map(({ startedAt }) => startedAt + DAY),
    ...Array.from(state.records.values(), r => r.expiresAt),
    ...state.retained.map(({ expiresAt }) => expiresAt),
  ];
  return times.length ? times.reduce((a, b) => Math.min(a, b)) : null;
}

/** The caller keeps the earliest alarm asked for. Each alarm asks for the next one. */
export function schedule(draft: Draft, woken: boolean): void {
  const due = deadline(draft.next);
  const isNews = woken || due !== deadline(draft.before);
  const times = [isNews ? due : null, draft.wakeAt].filter(at => at !== null);
  if (times.length) draft.effects.push({ type: "alarm", at: Math.min(...times) });
}
