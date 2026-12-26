import { linkedOutcome } from "#otp/outcomes";
import type { BusyState, SettleAction, State, Unresolved } from "./contract";
import {
  DAY, recipient, sameKey, sameTarget,
  type Draft, type Mail, type Pending, type Queued, type Sent,
} from "#otp/draft";
import { closeWindows, doubt, settleDoubt } from "#otp/runs";
import { unitsOf, withLines } from "#otp/units";
import * as wakes from "#otp/wakes";
import { isWake } from "#otp/wakes";

const RETAIN = 7 * DAY;
// onod answers a new paste with Busy(typing) and pushes nothing if it gives up. Unless it has to wait
// for the agent, it has given up or been confirmed within two such times.
const TYPING = 11_000;
// How long a turn waits for Rex. onod reads the tab again four times a second, and says when that works.
const REX_PATIENCE = 3_000;

export const isCurrent = (state: State, pending: Pending) => isWake(pending) ? wakes.tellsItsReader(state, pending)
  : recipient(state, pending.mail.target) === pending.key.session;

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

function isAboutItsReader(state: State, { source, target }: Mail): boolean {
  return source.type === "signal" && "orchestratorOf" in target
    && recipient(state, target) === source.worker;
}

export function receive(draft: Draft, session: string, record: string): void {
  const issued = draft.next.records.get(record);
  if (issued && issued.expiresAt > draft.now) wakes.strikeTurn(draft, session, issued.worker, issued.turn);
}

function retain(draft: Draft, mail: Mail): void {
  draft.next.retained = [...draft.next.retained, { mail, expiresAt: draft.now + RETAIN }];
}

/**
 * Put mail where its target can take it: the mailbox, or for 7 days on the shelf.
 * False if nobody should get it: an orchestrator does not supervise itself, or each of its turns would prompt the next.
 * An archived project wakes nobody with a timer, also with one that comes back.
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
  if (isAboutItsReader(draft.next, queued)) return false;
  if (mail.source.type === "timer" && draft.next.projects.get(mail.source.projectId)?.archived) return false;
  const { source } = queued;
  if (source.type === "signal") {
    const seen = new Set(draft.next.mailbox.filter(other => sameTarget(other.target, target))
      .flatMap(unitsOf).flatMap(({ events }) => events));
    if (unitsOf(queued).every(({ events }) => events.every(id => seen.has(id)))) return false;
    if (source.kind === "completed" && source.lines) {
      queued = withLines(queued, source.lines.filter(({ eventId }) => !seen.has(eventId)));
    }
    if (fresh && wakes.merge(draft, queued)) return true;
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
  const events = wakes.eventsOf(draft.next, key);
  if (events) {
    wakes.told(draft, key, events);
    return;
  }
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (!pending) {
    takenLate(draft, key, turn);
    return;
  }
  // After a handover the new orchestrator has not seen it. The attempt stays, so that if the role
  // returns before anyone else takes the message, onod answers from its receipt.
  if (!isCurrent(draft.next, pending)) {
    // The link waits on its attempt, and counts only if that attempt delivers the message.
    if (turn !== null && pending.turn === null) {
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
  const queued = mailbox.find(({ message }) => message === key.message);
  const mail = asked?.mail ?? (queued && promptOf(queued)) ?? inFlight.find(isIt)?.mail;
  if (!mail || recipient(draft.next, mail.target) !== key.session) return;
  draft.next.unresolved = unresolved.filter(other => other !== asked);
  if (asked && !sameKey(asked.key, key)) draft.settle(asked.key, "release");
  const known = asked && sameKey(asked.key, key) ? asked : null;
  delivered(draft, { mail, key, startedAt: draft.now, turn: known?.turn ?? null, outcome: known?.outcome ?? null }, turn);
}

/** onod abandoned this attempt, or it is too old to ask about. Only a person or a handover decides about a prompt. */
export function abandoned(draft: Draft, key: Unresolved): void {
  if (draft.next.unresolved.some(other => sameKey(other.key, key))) return;
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (pending) draft.next.inFlight = draft.next.inFlight.filter(other => other !== pending);
  // Also after a handover: the prompt can still come, and the role return.
  if (pending && isWake(pending)) {
    wakes.giveUp(draft, pending);
    return;
  }
  if (!pending || !isCurrent(draft.next, pending)) {
    if (!draft.next.pendingSettles.some(other => sameKey(other, key))) draft.settle(key, "release");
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
  draft.next.unresolved = draft.next.unresolved.filter(other => other !== pending);
  draft.settle(key, action);
  if (isWake(pending)) {
    if (action === "resend") wakes.resend(draft, pending, seen);
    else wakes[action](draft, pending);
    return;
  }
  const mail = promptOf(pending.mail);
  if (action === "read" || !mail) {
    delivered(draft, pending, null);
    return;
  }
  place(draft, seen === undefined ? mail : { ...mail, seen: { session: key.session, sequence: seen } });
}

/** A message whose session ended or lost the role goes to whoever is its target now. */
export function releaseMisdirected(draft: Draft): void {
  for (const pending of draft.next.unresolved) {
    if (isWake(pending) ? wakes.moveOn(draft, pending) : !isCurrent(draft.next, pending)) release(draft, pending);
  }
}

/** Moving a wake on can have replaced its entry. */
function release(draft: Draft, { key }: Pending): void {
  const pending = draft.next.unresolved.find(other => sameKey(other.key, key));
  if (pending) resolve(draft, pending, "release");
}

export function busy(draft: Draft, key: Unresolved, state: BusyState): Pending | undefined {
  const pending = draft.next.inFlight.find(other => sameKey(other.key, key));
  if (!pending) return undefined;
  const stillTyping = state === "typing";
  if (!stillTyping) settleDoubt(draft, key.attempt);
  const { typingSince = draft.now, ...known } = pending;
  const rest: Pending = { ...known, asks: Math.max((known.asks ?? 0) - 1, 0) };
  if (state === "rex_unavailable" && rest.mail.delivery === "turn") rest.rexGoneSince ??= draft.now;
  // If nothing was typed, the attempt is as good as new.
  const now: Pending = stillTyping ? { ...rest, typingSince }
    : { ...rest, startedAt: draft.now, sequence: draft.next.sessions.get(key.session)?.sequence ?? 0 };
  draft.next.inFlight = draft.next.inFlight.map(other => other === pending ? now : other);
  if (stillTyping) draft.wakeAt = draft.now + TYPING;
  if (waitsForRex(draft, now, state)) draft.wakeAt = (now.rexGoneSince ?? draft.now) + REX_PATIENCE;
  return now;
}

const waitsForRex = (draft: Draft, { rexGoneSince }: Pending, state: BusyState) =>
  state === "rex_unavailable" && rexGoneSince !== undefined && draft.now < rexGoneSince + REX_PATIENCE;

/**
 * Whether this answer refuses a turn for good. Busy(typing) does not say whose attempt it is. After any other answer
 * the attempt can still be typed if it was sent once more, so only the last answer counts.
 */
export const refuses = (draft: Draft, pending: Pending, state: BusyState): boolean =>
  state !== "typing" && !pending.asks && !waitsForRex(draft, pending, state);

/** onod's last word about this turn was that nothing of it is typed. */
export const isUntyped = ({ rexGoneSince, typingSince, asks }: Pending): boolean =>
  rexGoneSince !== undefined && typingSince === undefined && !asks;

/** What was sent over the last connection gets no answer over this one. */
export function forgetAsks(draft: Draft, host: string): void {
  draft.next.inFlight = draft.next.inFlight.map(pending =>
    pending.asks && draft.next.sessions.get(pending.key.session)?.host === host ? { ...pending, asks: 0 } : pending);
}

// ─── Dispatch ────────────────────────────────────────────────────────────────

const expired = (draft: Draft, { startedAt }: Pending) => startedAt + DAY <= draft.now;

/** What is typed as it is: a prompt, or the message of a timer. A signal is only named, by a wake. */
export function promptOf(mail: Mail | Sent): (Mail & Sent) | null {
  const { source } = mail;
  return source.type === "prompt" || source.type === "timer" ? { ...mail, source } : null;
}

/** Deliver once. Without a final answer the same attempt is repeated. */
export function deliver(draft: Draft, mail: Sent, session: string): void {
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
  const known = draft.next.sessions.get(session);
  const turn = known?.activeTurn ?? null;
  const { atRestIn: old, ...rest } = pending;
  const asked: Pending = draft.online(session) ? { ...rest, asks: (rest.asks ?? 0) + 1 } : rest;
  // Asked again, as after a reconnect, it was still sent at rest in the turn that is open.
  const now: Pending = turn !== null && (known?.ready || old === turn) ? { ...asked, atRestIn: turn } : asked;
  draft.next.inFlight = draft.next.inFlight.map(other => other === pending ? now : other);
  if (mail.source.type === "prompt") doubt(draft, pending.key.attempt, session);
  draft.session(session, { ready: false });
  const seen = mail.seen?.session === session && draft.knows(session, "recovery") ? { seen: mail.seen.sequence } : {};
  draft.send(session, { type: "deliver", delivery: { ...pending.key, text: mail.text, ...seen } });
}

const interruptsFirst = (a: Pick<Mail, "delivery">, b: Pick<Mail, "delivery">) =>
  Number(b.delivery === "interrupt") - Number(a.delivery === "interrupt");

/**
 * The oldest prompt or timer, or before that a wake for the signals that are older. Those that are not worth one stay, and do
 * not hold up the prompt.
 */
function nextFor(draft: Draft, session: string): Sent | null {
  const mine = draft.next.mailbox.filter(mail => recipient(draft.next, mail.target) === session);
  const [first] = mine.filter(({ source }) => source.type !== "signal").sort(interruptsFirst);
  const prompt = first ? promptOf(first) : null;
  if (prompt?.delivery === "interrupt") return prompt;
  const older = first ? mine.slice(0, mine.indexOf(first)) : mine;
  // One wake at a time. Asked again, it has the same text, whatever has come since.
  const open = draft.next.inFlight.filter(isWake)
    .find(pending => pending.key.session === session && wakes.tellsItsReader(draft.next, pending));
  if (!open) return wakes.assemble(draft, session, older) ?? prompt;
  const isOlder = older.flatMap(unitsOf).some(({ events }) => events.some(id => open.mail.source.events.includes(id)));
  return isOlder ? open.mail : prompt;
}

/** Give every ready session its next message, then ask again about attempts without an answer. */
export function dispatch(draft: Draft): void {
  closeWindows(draft);
  wakes.tidy(draft);
  for (const pending of draft.next.inFlight) {
    if (expired(draft, pending) && isCurrent(draft.next, pending)) abandoned(draft, pending.key);
  }
  const waiting = [...draft.next.mailbox].sort(interruptsFirst);
  const sent = new Set<string>();
  for (const session of new Set(waiting.map(mail => recipient(draft.next, mail.target)))) {
    if (session === null || !draft.next.sessions.get(session)?.ready || !draft.online(session)) continue;
    const mail = nextFor(draft, session);
    if (!mail) continue;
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
