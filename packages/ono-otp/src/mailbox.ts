import type { SettleAction, State, Submission, Unresolved } from "./contract";
import {
  DAY, recipient, sameKey, sameTarget,
  type Draft, type Mail, type Pending, type Queued,
} from "#otp/draft";

const RETAIN = 7 * DAY;
// onod answers a new paste with Busy(typing) and pushes nothing if it gives up.
// It has given up or been confirmed 200 ms plus two five second waits later.
const TYPING = 11_000;

export const isCurrent = (state: State, pending: Pending) =>
  recipient(state, pending.mail.target) === pending.key.session;

/**
 * A link that comes while another session has the role. It waits among the submissions under its own
 * attempt ID, and counts only if that attempt turns out to be the one that delivered the message.
 */
const parkedKey = ([id, submission]: [string, Submission]): Unresolved | null =>
  submission.status === "delivered" && submission.key.attempt === id ? submission.key : null;

function parkLink(draft: Draft, key: Unresolved, turn: string): void {
  draft.next.submissions = new Map(draft.next.submissions)
    .set(key.attempt, { id: key.attempt, status: "delivered", key, turn });
}

export function dropLinks(draft: Draft, matches: (key: Unresolved) => boolean): void {
  const kept = [...draft.next.submissions].filter(entry => {
    const key = parkedKey(entry);
    return key === null || !matches(key);
  });
  if (kept.length < draft.next.submissions.size) draft.next.submissions = new Map(kept);
}

/** Settle a message for good, with the turn of this attempt if any link named it. */
function delivered(draft: Draft, { mail, key }: Pending, turn: string | null): void {
  const parked = draft.next.submissions.get(key.attempt);
  const linked = parked?.status === "delivered" && sameKey(parked.key, key) ? parked.turn : null;
  forget(draft, key.message);
  draft.submission(mail, id => ({ id, status: "delivered", key, turn: turn ?? linked }));
}

/** Forget a message and every attempt at it. Late answers then match nothing. */
export function forget(draft: Draft, message: string): void {
  dropLinks(draft, key => key.message === message);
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
  return source.type === "signal" && "coordinatorOf" in target
    && recipient(state, target) === source.worker;
}

function retain(draft: Draft, mail: Mail): void {
  draft.next.retained = [...draft.next.retained, { mail, expiresAt: draft.now + RETAIN }];
}

/**
 * Put mail where its target can take it: the mailbox, or for 7 days on the shelf.
 * False if nobody should get it: a coordinator does not supervise itself, or each of its turns
 * would prompt the next, and a replaced block is old news.
 */
export function place(draft: Draft, mail: Mail): boolean {
  let { target } = mail;
  if ("session" in target && recipient(draft.next, target) === null) {
    const project = draft.next.sessions.get(target.session)?.assignment.projectId;
    if (mail.source.type !== "signal" || !project) {
      retain(draft, mail);
      return true;
    }
    target = { coordinatorOf: project };
  }
  const queued: Queued = { ...mail, target, delivery: mail.delivery === "turn" ? "followUp" : mail.delivery };
  if (isReplaced(draft.next, queued) || isAboutItsReader(draft.next, queued)) return false;
  const { source } = queued;
  if (source.type === "signal" && draft.next.mailbox.some(other => other.source.type === "signal"
    && other.source.eventId === source.eventId && sameTarget(other.target, target))) return false;
  // A returning message goes back to its place by age. An interrupt goes ahead of its session's mail.
  const later = draft.next.mailbox.findIndex(other => other.delivery !== "interrupt"
    && (queued.delivery === "interrupt" ? sameTarget(other.target, target) : other.createdAt > queued.createdAt));
  const at = later < 0 ? draft.next.mailbox.length : later;
  draft.next.mailbox = [...draft.next.mailbox.slice(0, at), queued, ...draft.next.mailbox.slice(at)];
  draft.submission(queued, id => ({ id, status: "queued" }));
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
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (!pending) {
    if (!draft.next.unresolved.some(other => sameKey(other.key, key))) confirm(draft, key);
    return;
  }
  confirm(draft, key);
  // After a handover the new coordinator has not seen it. The attempt stays, so that if the role
  // returns before anyone else takes the message, onod answers from its receipt.
  if (!isCurrent(draft.next, pending)) {
    if (turn !== null && pending.mail.source.type === "prompt") parkLink(draft, key, turn);
    return;
  }
  delivered(draft, pending, turn);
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
  draft.submission(pending.mail, id => ({ id, status: "unconfirmed", key }));
}

/** Moves the message. The tab stays closed until onod reports its gate open. */
export function resolve(draft: Draft, pending: Pending, action: SettleAction): void {
  const { key, mail } = pending;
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
  if (stillTyping) {
    draft.wakeAt = draft.now + TYPING;
    return pending;
  }
  // Nothing was typed, so the attempt is as good as new.
  draft.next.inFlight = draft.next.inFlight.map(other =>
    other === pending ? { ...pending, startedAt: draft.now } : other);
  return pending;
}

// ─── Dispatch ────────────────────────────────────────────────────────────────

const expired = (draft: Draft, { startedAt }: Pending) => startedAt + DAY <= draft.now;

/** Deliver once. Without a final answer the same attempt is repeated. */
export function deliver(draft: Draft, mail: Mail, session: string): void {
  let pending = draft.next.inFlight.find(({ key }) => key.message === mail.message && key.session === session);
  if (!pending) {
    pending = {
      mail, key: { message: mail.message, session, attempt: draft.id("attempt") }, startedAt: draft.now,
    };
    draft.next.inFlight = [...draft.next.inFlight, pending];
  }
  draft.session(session, { ready: false });
  draft.send(session, { type: "deliver", delivery: { ...pending.key, text: mail.text } });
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
