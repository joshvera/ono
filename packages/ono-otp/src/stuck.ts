// A prompt to a worker that waits for somebody, and not for a turn (RFD 0007). The project's orchestrator hears of it, once
// for each cause.
import type { Session, State, StuckCause } from "./contract";
import { recipient, sameTarget, type Draft, type Queued, type Sent } from "#otp/draft";
import { forget, place } from "#otp/mailbox";
import { sessionStatus } from "#otp/queries";
import { aboutOf, format, stuck as words } from "#otp/signals";

type Stuck = State["stuck"] extends ReadonlyMap<string, infer T> ? T : never;
type Prompt = { worker: Session; requestId: string; isUndecided: boolean };

const MINUTE = 60_000;
const LIMIT = 5 * MINUTE;
/** A new cause has to last, and after a reconnect onod says how its tabs are now. */
const WAIT = MINUTE;

// ─── Why a prompt is stuck ───────────────────────────────────────────────────

/** Those that nobody has taken, by message. A prompt to the role is not meant: its reader would hear of itself. */
function open(state: State): ReadonlyMap<string, Prompt> {
  const prompts = new Map<string, Prompt>();
  const add = ({ message, source, target }: Queued | Sent, isUndecided: boolean) => {
    if (source.type !== "prompt" || !("session" in target)) return;
    const worker = state.sessions.get(target.session);
    if (worker && !worker.ended) prompts.set(message, { worker, requestId: source.requestId, isUndecided });
  };
  for (const mail of state.mailbox) add(mail, false);
  for (const { mail } of state.inFlight) add(mail, false);
  for (const { mail } of state.unresolved) add(mail, true);
  return prompts;
}

/**
 * Also while it waits for a person, which is reported as blocked. A turn that is long over shows as open again once the
 * next delivery has shut the gate. That it was open is remembered by the silence.
 */
function isInTurn(worker: Session): boolean {
  const status = sessionStatus(worker);
  return status === "input_required" || (status === "working" && worker.silence !== null);
}

/** The first that holds, or null if the prompt only waits for its turn. */
function causeOf(state: State, { worker, isUndecided }: Prompt): StuckCause | null {
  if (worker.archived) return null;
  if (isUndecided) return "unconfirmed";
  // What was last heard of a worker proves nothing while its host is offline.
  if (state.hosts.get(worker.host)?.online !== true) return "offline";
  if (isInTurn(worker)) return null;
  const isShut = state.refusals.has(worker.id) || state.uncleared.some(({ key }) => key.session === worker.id);
  return isShut ? "composer" : null;
}

// ─── The clock ───────────────────────────────────────────────────────────────

/** The clock goes on from one cause to the next, and begins anew after there was none. */
function follow(state: State, now: number, prompt: Prompt, old: Stuck | undefined): Stuck {
  const { worker } = prompt;
  const project = worker.assignment.projectId;
  const cause = causeOf(state, prompt);
  const goesOn = old !== undefined && (old.cause === null) === (cause === null);
  const isIdle = cause === null && (worker.archived || project === null);
  const since = isIdle ? null : (goesOn ? old.since : null) ?? now;
  if (old && old.project === project && old.cause === cause && old.since === since) return old;
  const isNew = cause !== null && cause !== old?.cause;
  return {
    worker: worker.id, project, cause, since,
    notBefore: isNew ? now + WAIT : old?.notBefore ?? now,
    // Another project's orchestrator has heard nothing.
    told: old?.project === project ? old.told : [],
  };
}

/** After every input. It compares with what is stored, so that no place in the code has to start or stop a clock. */
export function sync(draft: Draft): void {
  const { stuck } = draft.next;
  const prompts = open(draft.next);
  const entries = new Map<string, Stuck>();
  for (const message of new Set([...stuck.keys(), ...prompts.keys()])) {
    const prompt = prompts.get(message);
    if (prompt) entries.set(message, follow(draft.next, draft.now, prompt, stuck.get(message)));
  }
  const isSame = entries.size === stuck.size && [...entries].every(([message, entry]) => stuck.get(message) === entry);
  if (!isSame) draft.next.stuck = entries;
  withdraw(draft, ({ source, target }) => {
    const entry = entries.get(source.prompt);
    return !entry || entry.cause !== source.cause || !canBeTold(draft.next, entry)
      || !sameTarget(target, { orchestratorOf: entry.project });
  });
}

/** What was known before the connection broke can be over, also if nobody had noticed that it was gone. */
export function reconnect(draft: Draft, host: string): void {
  const { stuck, sessions } = draft.next;
  const isHere = ({ worker, cause }: Stuck) => cause !== null && sessions.get(worker)?.host === host;
  if (![...stuck.values()].some(isHere)) return;
  draft.next.stuck = new Map([...stuck].map(([message, entry]) =>
    [message, isHere(entry) ? { ...entry, notBefore: draft.now + WAIT } : entry]));
}

// ─── Who is to be told ───────────────────────────────────────────────────────

type Alert = Queued & { source: Extract<Queued["source"], { type: "signal"; kind: "stuck" }> };
const isAlert = (mail: Queued): mail is Alert => mail.source.type === "signal" && mail.source.kind === "stuck";

/** Nobody hears of itself, or for an archived project. A vacant role hears of it later. */
const canBeTold = (state: State, entry: Stuck): entry is Stuck & { project: string } => entry.project !== null
  && state.projects.get(entry.project)?.archived === false
  && recipient(state, { orchestratorOf: entry.project }) !== entry.worker;

/** An alert that is still in the mailbox was read by nobody, so it does not count as told. */
function withdraw(draft: Draft, isGone: (alert: Alert) => boolean): void {
  for (const alert of draft.next.mailbox.filter(isAlert).filter(isGone)) {
    const { prompt, cause } = alert.source;
    forget(draft, alert.message);
    const entry = draft.next.stuck.get(prompt);
    if (!entry?.told.includes(cause)) continue;
    draft.next.stuck = new Map(draft.next.stuck).set(prompt, { ...entry, told: entry.told.filter(other => other !== cause) });
  }
}

/** Before the mail about the role's new holder is dropped, or it would look as if somebody had read this. */
export function untell(draft: Draft, project: string, worker: string): void {
  withdraw(draft, ({ source, target }) => source.worker === worker && sameTarget(target, { orchestratorOf: project }));
}

/** When there is something to do: an alert, or without a cause another look at whether the host still answers. */
function dueAt(state: State, entry: Stuck): number | null {
  const { cause, since, notBefore, told } = entry;
  if (since === null) return null;
  if (cause === null) return since + LIMIT;
  return told.includes(cause) || !canBeTold(state, entry) ? null : Math.max(since + LIMIT, notBefore);
}

export const deadlines = (state: State): readonly number[] =>
  Array.from(state.stuck.values(), entry => dueAt(state, entry)).filter(at => at !== null);

/** On an alarm. The caller has already dropped the connections that have died, so a look only has to move on. */
export function wake(draft: Draft): void {
  sync(draft);
  for (const [message, { worker, requestId }] of open(draft.next)) {
    const entry = draft.next.stuck.get(message);
    const at = entry ? dueAt(draft.next, entry) : null;
    if (!entry || at === null || at > draft.now) continue;
    const { cause, since } = entry;
    if (cause !== null && since !== null && canBeTold(draft.next, entry)) {
      const about = aboutOf(worker);
      const eventId = `${message}.stuck.${entry.project}.${cause}`;
      place(draft, {
        delivery: "followUp", message: eventId, target: { orchestratorOf: entry.project }, createdAt: draft.now,
        text: format("stuck", about, worker.id, words(cause, requestId, Math.floor((draft.now - since) / MINUTE))),
        source: { type: "signal", kind: "stuck", worker: worker.id, eventId, about, prompt: message, cause },
      });
    }
    const next = cause === null ? { ...entry, since: draft.now } : { ...entry, told: [...entry.told, cause] };
    draft.next.stuck = new Map(draft.next.stuck).set(message, next);
  }
}
