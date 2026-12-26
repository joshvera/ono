// Prompts to a worker that wait for its turn to end (RFD 0012). That is normal, until it takes long: then the project's
// orchestrator hears of it, once for each prompt. One that waits for somebody is stuck, which is another matter (stuck.ts).
//
// No notice is stored. That a prompt waits is seen from the prompt itself, whenever there is a wake to write, so nothing has
// to be taken back when it is over. Only what the role has read is remembered.
import type { Session, State, WaitsBehind } from "./contract";
import type { Item } from "#otp/compose";
import { recipient, without, type Draft, type Queued, type Sent } from "#otp/draft";
import { isInTurn, sessionStatus } from "#otp/queries";
import { aboutOf, address, turnName, waiting as words } from "#otp/signals";

type Letter = Pick<Queued, "message" | "target" | "createdAt"> & { requestId: string };

const MINUTE = 60_000;
/** Of 100 turns about 95 are over by then. A worker that goes on writing is reported only after 3 hours. */
const LIMIT = 20 * MINUTE;
/** After a reconnect, so that onod can send what it has logged. */
const LOG_WAIT = MINUTE;

const promptsIn = (mails: readonly (Queued | Sent)[]): readonly Letter[] => mails.flatMap(({ message, target, createdAt, source }) =>
  source.type === "prompt" ? [{ message, target, createdAt, requestId: source.requestId }] : []);
const isUndecided = ({ unresolved }: State, message: string) => unresolved.some(({ key }) => key.message === message);

// ─── What waits behind a turn ────────────────────────────────────────────────

/**
 * From what is known, and what was last heard proves nothing while the host is offline. An attempt without an answer can
 * be what has begun the turn, and so can one that a person decides about.
 */
const isBehind = (state: State, worker: Session, message: string) => isInTurn(worker)
  && state.hosts.get(worker.host)?.online === true
  && !isUndecided(state, message)
  && state.inFlight.every(({ key, refused }) => key.message !== message || refused === true);

/** In the order in which the worker gets them. */
function behind(state: State, worker: Session): readonly Letter[] {
  return promptsIn(state.mailbox)
    .filter(({ message, target }) => recipient(state, target) === worker.id && isBehind(state, worker, message));
}

/** For the answer to agents_prompt. */
export function waitsBehind(state: State, message: string): WaitsBehind | null {
  const mail = state.mailbox.find(other => other.message === message);
  const worker = mail && state.sessions.get(recipient(state, mail.target) ?? "");
  if (!worker) return null;
  const ahead = behind(state, worker).findIndex(other => other.message === message);
  return ahead < 0 ? null : { turn: worker.activeTurn, ahead };
}

// ─── What the role has read ──────────────────────────────────────────────────

/** event is what a wake calls it, and reader whoever holds the role. */
type Unread = { event: string; reader: string | null; project: string; worker: Session; mail: Letter };

/** That nobody has taken. A person can still have one sent again that they decide about. */
const open = ({ mailbox, unresolved }: State): readonly Letter[] =>
  promptsIn([...mailbox, ...unresolved.map(({ mail }) => mail)]);

/**
 * The prompts to workers of which their project's role has not read, whether or not they wait behind a turn just now. One to
 * the role is not meant: its reader would hear of itself. An archived project or worker is quiet.
 */
export function unread(state: State): readonly Unread[] {
  return open(state).flatMap(mail => {
    const worker = "session" in mail.target ? state.sessions.get(mail.target.session) : undefined;
    const project = worker?.assignment.projectId ?? null;
    if (!worker || worker.ended || worker.archived || project === null) return [];
    if (state.projects.get(project)?.archived !== false || state.toldWaits.get(mail.message) === project) return [];
    return [{ event: `${mail.message}.waiting.${project}`, reader: recipient(state, { orchestratorOf: project }), project, worker, mail }];
  });
}

/** This session has taken a wake with these events. What somebody else is to read by now, they have not read. */
export function read(draft: Draft, session: string, events: ReadonlySet<string>): void {
  for (const { event, reader, project, mail } of unread(draft.next)) {
    if (reader === session && events.has(event)) draft.next.toldWaits = new Map(draft.next.toldWaits).set(mail.message, project);
  }
}

/** What was known before the connection broke can be over, also if nobody had noticed that it was gone. */
export function reconnect(draft: Draft, host: string): void {
  draft.next.catchingUp = new Map(draft.next.catchingUp).set(host, draft.now + LOG_WAIT);
}

/** Forgets what no longer matters. */
export function tidy(draft: Draft): void {
  const { next } = draft;
  const messages = new Set(open(next).map(({ message }) => message));
  for (const message of next.toldWaits.keys()) {
    if (!messages.has(message)) next.toldWaits = without(next.toldWaits, message);
  }
  for (const [host, until] of next.catchingUp) {
    if (until <= draft.now) next.catchingUp = without(next.catchingUp, host);
  }
}

// ─── What a wake says ────────────────────────────────────────────────────────

/** Until when nothing is to be said of this worker's prompts. */
const caughtUpAt = (state: State, { host }: Session) => state.catchingUp.get(host) ?? 0;

/** When there will be something to tell. What is due already goes out as soon as its reader is free, and that is an input. */
export const deadlines = (state: State, now: number): readonly number[] => unread(state)
  .filter(({ worker, mail }) => isBehind(state, worker, mail.message))
  .map(({ worker, mail }) => Math.max(mail.createdAt + LIMIT, caughtUpAt(state, worker)))
  .filter(at => at > now);

/**
 * The signals for this session, with what is to be said of prompts. If one says that a worker is silent, the prompts go with
 * it, however young they are. Otherwise there is a line of their own as soon as one of them was due at this time.
 * The events are those of the prompts in the words, so whoever has the wake has read of just these. Nobody hears of itself:
 * a session's own prompt goes in before what was due after it came.
 */
export function withPrompts(
  draft: Draft, session: string, items: readonly Item[], undecided: ReadonlySet<string>, at: number,
): readonly Item[] {
  const { next, now } = draft;
  const isSayable = (worker: Session) => caughtUpAt(next, worker) <= now;
  const byWorker = new Map<string, Unread[]>();
  for (const entry of unread(next)) {
    const { event, reader, worker, mail } = entry;
    if (reader !== session || undecided.has(event)) continue;
    if (isSayable(worker) && isBehind(next, worker, mail.message)) byWorker.set(worker.id, [...byWorker.get(worker.id) ?? [], entry]);
  }
  const eventsOf = (worker: string) => (byWorker.get(worker) ?? []).map(({ event }) => event);
  const beside = items.map((item): Item => {
    const worker = item.kind === "silent" ? next.sessions.get(item.worker) : undefined;
    const all = worker && isSayable(worker) ? behind(next, worker) : [];
    if (!all.length) return item;
    return { ...item, events: [...item.events, ...eventsOf(item.worker)], detail: `${item.detail}. ${sentence(all, now, "it")}`, isAboutPrompts: true };
  });
  const silent = new Set(items.filter(({ kind }) => kind === "silent").map(({ worker }) => worker));
  const alone = [...byWorker].flatMap(([id, entries]): Item[] => {
    const [first] = entries;
    if (!first || silent.has(id) || !entries.some(({ mail }) => mail.createdAt + LIMIT <= at)) return [];
    const { worker, project } = first;
    const before = behind(next, worker).filter(({ message }) => next.toldWaits.get(message) === project).length;
    const reported = before ? ` (${before} more ${before === 1 ? "was" : "were"} reported before)` : "";
    return [{
      worker: id, name: address(aboutOf(worker), id), kind: "waiting", events: eventsOf(id), plainTurn: null, isHeld: false,
      detail: sentence(entries.map(({ mail }) => mail), now, turnOf(worker)) + reported, isAboutPrompts: true,
    }];
  });
  return [...beside, ...alone];
}

function turnOf(worker: Session): string {
  const turn = worker.activeTurn === null ? "a question" : turnName(worker.activeTurn, worker.id);
  return sessionStatus(worker) === "input_required" ? `${turn}, which waits for a person` : turn;
}

function sentence(prompts: readonly Letter[], now: number, where: string): string {
  const oldest = prompts.reduce((at, { createdAt }) => Math.min(at, createdAt), now);
  return words(prompts.map(({ requestId }) => requestId), Math.floor((now - oldest) / MINUTE), where);
}
