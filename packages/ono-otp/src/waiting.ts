// Prompts to a worker that wait for its turn to end (RFD 0012). That is normal, until it takes long: then the project's
// orchestrator hears of it, once for each prompt. One that waits for somebody is stuck, which is another matter (stuck.ts).
import type { Session, State, WaitsBehind } from "./contract";
import { recipient, sameTarget, without, type Draft, type Queued } from "#otp/draft";
import { forget, place } from "#otp/mailbox";
import { isInTurn, sessionStatus } from "#otp/queries";
import { aboutOf, format, turnName, waiting as words } from "#otp/signals";

type Wait = State["waits"] extends ReadonlyMap<string, infer T> ? T : never;
type Letter = Queued & { source: { type: "prompt" } };
type Prompt = { worker: Session; mail: Letter };

const MINUTE = 60_000;
/** Of 100 turns about 95 are over by then. A worker that goes on writing is reported only after 3 hours. */
const LIMIT = 20 * MINUTE;
/** After a reconnect, so that onod can send what it has logged. */
const LOG_WAIT = MINUTE;

const isPrompt = (mail: Queued): mail is Letter => mail.source.type === "prompt";

// ─── What waits behind a turn ────────────────────────────────────────────────

/**
 * From what is known, and what was last heard proves nothing while the host is offline. An attempt without an answer can
 * be what has begun the turn.
 */
const isBehind = (state: State, worker: Session, message: string) => isInTurn(worker)
  && state.hosts.get(worker.host)?.online === true
  && state.inFlight.every(({ key, refused }) => key.message !== message || refused === true);

/** In the order in which the worker gets them. */
function behind(state: State, worker: Session): readonly Letter[] {
  return state.mailbox.filter(isPrompt)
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

// ─── What is remembered ──────────────────────────────────────────────────────

/** Those that a notice can be about, by message. A prompt to the role is not meant: its reader would hear of itself. */
function open(state: State): ReadonlyMap<string, Prompt> {
  const prompts = new Map<string, Prompt>();
  for (const mail of state.mailbox.filter(isPrompt)) {
    const worker = "session" in mail.target ? state.sessions.get(mail.target.session) : undefined;
    if (worker && !worker.ended) prompts.set(mail.message, { worker, mail });
  }
  return prompts;
}

function remember(draft: Draft, message: string, wait: Wait): void {
  const { waits } = draft.next;
  if (wait.told || wait.notBefore !== null) draft.next.waits = new Map(waits).set(message, wait);
  else if (waits.has(message)) draft.next.waits = without(waits, message);
}

/** After every input, so that no place in the code has to take a notice back. */
export function sync(draft: Draft): void {
  const prompts = open(draft.next);
  for (const [message, wait] of draft.next.waits) {
    const prompt = prompts.get(message);
    if (!prompt) draft.next.waits = without(draft.next.waits, message);
    // Another project's orchestrator has heard nothing.
    else if (prompt.worker.assignment.projectId !== wait.project) {
      remember(draft, message, { ...wait, project: prompt.worker.assignment.projectId, told: false });
    }
  }
  // While its prompt only does not wait behind a turn just now, a notice stays: the next turn may have begun already.
  withdraw(draft, ({ source, target }) => {
    const prompt = prompts.get(source.prompt);
    const project = prompt ? projectToTell(draft.next, prompt.worker) : null;
    return project === null || !sameTarget(target, { orchestratorOf: project });
  });
}

/** What was known before the connection broke can be over, also if nobody had noticed that it was gone. */
export function reconnect(draft: Draft, host: string): void {
  for (const [message, { worker }] of open(draft.next)) {
    if (worker.host !== host) continue;
    const told = draft.next.waits.get(message)?.told ?? false;
    remember(draft, message, { project: worker.assignment.projectId, notBefore: draft.now + LOG_WAIT, told });
  }
}

// ─── Who is to be told ───────────────────────────────────────────────────────

type Notice = Queued & { source: Extract<Queued["source"], { type: "signal"; kind: "waiting" }> };
const isNotice = (mail: Queued): mail is Notice => mail.source.type === "signal" && mail.source.kind === "waiting";

/** Nobody hears of itself, or for an archived project. A vacant role hears of it later. */
function projectToTell(state: State, { id, assignment: { projectId } }: Session): string | null {
  if (projectId === null || state.projects.get(projectId)?.archived !== false) return null;
  return recipient(state, { orchestratorOf: projectId }) === id ? null : projectId;
}

/** A notice that is still in the mailbox was read by nobody, so it does not count as told. */
function withdraw(draft: Draft, isGone: (notice: Notice) => boolean): void {
  for (const notice of draft.next.mailbox.filter(isNotice).filter(isGone)) {
    forget(draft, notice.message);
    const wait = draft.next.waits.get(notice.source.prompt);
    if (wait) remember(draft, notice.source.prompt, { ...wait, told: false });
  }
}

/** Before the mail about the role's new holder is dropped, or it would look as if somebody had read this. */
export function untell(draft: Draft, project: string, worker: string): void {
  withdraw(draft, ({ source, target }) => source.worker === worker && sameTarget(target, { orchestratorOf: project }));
}

/** When there is something to do. A notice that a reconnect holds up needs an alarm too, or nothing would send it. */
function dueAt(state: State, [message, { worker, mail }]: [string, Prompt]): number | null {
  if (!isBehind(state, worker, message) || projectToTell(state, worker) === null) return null;
  const { told, notBefore } = state.waits.get(message) ?? { told: false, notBefore: null };
  if (!told) return Math.max(mail.createdAt + LIMIT, notBefore ?? 0);
  return state.mailbox.some(other => isNotice(other) && other.source.prompt === message) ? notBefore : null;
}

export const deadlines = (state: State): readonly number[] =>
  Array.from(open(state), prompt => dueAt(state, prompt)).filter(at => at !== null);

/**
 * On an alarm. As soon as one prompt has waited for too long, all that wait for the same worker are told together. silent
 * are the workers whose silence the role hears of now. That names their prompts, so these count as told with it.
 */
export function wake(draft: Draft, silent: ReadonlySet<string>): void {
  sync(draft);
  for (const [message, wait] of draft.next.waits) {
    if (wait.notBefore !== null && wait.notBefore <= draft.now) remember(draft, message, { ...wait, notBefore: null });
  }
  const { next } = draft;
  const untold = [...open(next)].filter(([message, { worker }]) => {
    const wait = next.waits.get(message);
    return !wait?.told && !wait?.notBefore && isBehind(next, worker, message);
  });
  const due = new Set(untold.filter(([, { mail }]) => mail.createdAt + LIMIT <= draft.now).map(([, { worker }]) => worker.id));
  for (const [message, prompt] of untold) {
    const { worker } = prompt;
    const project = projectToTell(next, worker);
    if (project === null || !(due.has(worker.id) || silent.has(worker.id))) continue;
    const about = aboutOf(worker);
    const eventId = `${message}.waiting.${project}`;
    place(draft, {
      delivery: "followUp", message: eventId, target: { orchestratorOf: project }, createdAt: draft.now,
      text: format("waiting", about, worker.id, sentence(draft, worker, [prompt.mail])),
      source: { type: "signal", kind: "waiting", worker: worker.id, eventId, about, prompt: message },
    });
    remember(draft, message, { project, notBefore: null, told: true });
  }
}

// ─── What a wake says ────────────────────────────────────────────────────────

// A notice can wait for hours itself. So its words are made when the wake is, from what is true then.

/** Whether this notice is true now. If not, it stays for later. */
export function isTrue(state: State, notice: Queued): boolean {
  if (!isNotice(notice)) return true;
  const { prompt, worker: id } = notice.source;
  const worker = state.sessions.get(id);
  return worker !== undefined && isBehind(state, worker, prompt) && (state.waits.get(prompt)?.notBefore ?? null) === null;
}

function sentence(draft: Draft, worker: Session, prompts: readonly Letter[], where?: string): string {
  const oldest = prompts.reduce((at, { createdAt }) => Math.min(at, createdAt), draft.now);
  const turn = worker.activeTurn === null ? "a question" : turnName(worker.activeTurn, worker.id);
  const asks = sessionStatus(worker) === "input_required" ? ", which waits for a person" : "";
  return words(prompts.map(({ source }) => source.requestId), Math.floor((draft.now - oldest) / MINUTE), where ?? turn + asks);
}

/** For these notices about one worker. */
export function tell(draft: Draft, id: string, notices: readonly Queued[]): string | null {
  const { next } = draft;
  const worker = next.sessions.get(id);
  if (!worker) return null;
  const named = new Set(notices.filter(isNotice).map(({ source }) => source.prompt));
  const unread = new Set(next.mailbox.filter(isNotice).map(({ source }) => source.prompt));
  const all = behind(next, worker);
  const before = all.filter(({ message }) => next.waits.get(message)?.told && !unread.has(message)).length;
  const now = sentence(draft, worker, all.filter(({ message }) => named.has(message)));
  return before ? `${now} (${before} more ${before === 1 ? "was" : "were"} reported before)` : now;
}

/** For the notice that this worker is silent: every prompt that waits, or null without any. */
export function besideSilence(draft: Draft, id: string): string | null {
  const worker = draft.next.sessions.get(id);
  const all = worker ? behind(draft.next, worker) : [];
  return worker && all.length ? sentence(draft, worker, all, "it") : null;
}
