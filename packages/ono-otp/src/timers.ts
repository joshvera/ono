// Messages to a project's orchestrator that are due later (RFD 0005, section 2). A timer belongs to the role: whoever
// holds it when the message can be delivered gets it.
import type { Commands, ProjectSnapshot, State } from "./contract";
import { invalid, nameKey, notFound, without, type Draft, type Refusal } from "#otp/draft";
import { forget, place } from "#otp/mailbox";
import { inline } from "#otp/signals";

type Args<K extends keyof Commands> = Commands[K]["args"];
type Timer = State["timers"] extends ReadonlyMap<string, infer T> ? T : never;
type Listed = ProjectSnapshot["timers"][number];
type Known = Listed & { id: string };

const MINUTE = 60_000;
/** In a project, running or waiting. A vacant role would collect them without end. */
const LIMIT = 20;

/** Each timer of a project and each message of one, those that are still running first. */
function known(state: Pick<State, "timers" | "mailbox" | "inFlight" | "unresolved">, project: string): readonly Known[] {
  const attempts = [...state.inFlight, ...state.unresolved];
  const attempted = new Set(attempts.map(({ key }) => key.message));
  const messages = new Map([...state.mailbox, ...attempts.map(({ mail }) => mail)].map(mail => [mail.message, mail.source]));
  return [
    ...[...state.timers.values()].filter(({ projectId }) => projectId === project)
      .map(({ id, name, note, dueAt }): Known => ({ id, name, note, dueAt, state: "running" })),
    ...[...messages].flatMap(([id, source]): Known[] => source.type !== "timer" || source.projectId !== project ? []
      : [{ id, name: source.name, note: source.note, dueAt: source.dueAt, state: attempted.has(id) ? "unconfirmed" : "waiting" }]),
  ];
}

const RANK: Record<Listed["state"], number> = { running: 0, waiting: 1, unconfirmed: 2 };

/** One for each name. An old message that somebody may have does not hide the timer that was set since. */
export function timersOf(state: Parameters<typeof known>[0], project: string): readonly Listed[] {
  const byName = new Map<string, Known>();
  for (const timer of [...known(state, project)].sort((a, b) => RANK[a.state] - RANK[b.state])) {
    const key = nameKey(timer.name);
    if (!byName.has(key)) byName.set(key, timer);
  }
  return [...byName.values()].sort((a, b) => a.dueAt - b.dueAt)
    .map(({ name, note, dueAt, state: now }) => ({ name, note, dueAt, state: now }));
}

/** Takes back what nobody can have seen. A message with an attempt stays, since its reader may have it. */
function withdraw(draft: Draft, project: string, name: string): boolean {
  const gone = known(draft.next, project).filter(timer => timer.state !== "unconfirmed" && nameKey(timer.name) === nameKey(name));
  for (const { id, state } of gone) {
    if (state === "running") draft.next.timers = without(draft.next.timers, id);
    else forget(draft, id);
  }
  return gone.length > 0;
}

/** It is in the first line of the message. */
function checkName(name: string): Refusal {
  if (!name) return invalid("name", "A timer needs a name.");
  if ([...name].length > 64) return invalid("name", "At most 64 characters.");
  return /[\p{Cc}\p{Zl}\p{Zp}]/u.test(name) ? invalid("name", "Expected one line without control characters.") : undefined;
}

export function set(draft: Draft, args: Args<"projects_timer_set">): Refusal {
  const { projectId, minutes, note } = args;
  const project = draft.next.projects.get(projectId);
  if (!project) return notFound("project", projectId);
  if (project.archived) return { code: "archived" };
  const name = args.name.trim();
  const refusal = checkName(name);
  if (refusal) return refusal;
  const replaced = withdraw(draft, projectId, name);
  // Counted after that, so that replacing one is never refused.
  if (known(draft.next, projectId).filter(({ state }) => state !== "unconfirmed").length >= LIMIT) {
    return { code: "too_many_timers", limit: LIMIT };
  }
  const timer = { name, note, dueAt: draft.now + minutes * MINUTE };
  const id = draft.id("timer");
  draft.next.timers = new Map(draft.next.timers).set(id, { ...timer, id, projectId, setAt: draft.now });
  draft.response = { timer, replaced };
  return undefined;
}

export function cancel(draft: Draft, { projectId, name }: Args<"projects_timer_cancel">): Refusal {
  if (!draft.next.projects.has(projectId)) return notFound("project", projectId);
  const isRemoved = withdraw(draft, projectId, name.trim());
  // What is left under this name has an attempt.
  const isLeft = known(draft.next, projectId).some(timer => nameKey(timer.name) === nameKey(name.trim()));
  draft.response = { status: isLeft ? "unconfirmed" : isRemoved ? "cancelled" : "not_found" };
  return undefined;
}

/** Goes further than a cancel, as it promises nobody that a message was not read. What a person decides about stays. */
export function archive(draft: Draft, project: string): void {
  draft.next.timers = new Map([...draft.next.timers].filter(([, { projectId }]) => projectId !== project));
  for (const { message, source } of draft.next.mailbox) {
    if (source.type === "timer" && source.projectId === project) forget(draft, message);
  }
}

const ago = (minutes: number) => `${minutes} minute${minutes === 1 ? "" : "s"}`;

/** On an alarm. In one commit a timer goes and its message comes, also if the mailbox is full. */
export function fire(draft: Draft): void {
  const due = [...draft.next.timers.values()].filter(({ dueAt }) => dueAt <= draft.now).sort((a, b) => a.dueAt - b.dueAt);
  for (const timer of due) {
    draft.next.timers = without(draft.next.timers, timer.id);
    place(draft, {
      delivery: "followUp", message: timer.id, target: { orchestratorOf: timer.projectId }, createdAt: draft.now,
      text: textOf(timer, draft.next.projects.get(timer.projectId)?.name ?? timer.projectId),
      source: { type: "timer", projectId: timer.projectId, name: timer.name, note: timer.note, dueAt: timer.dueAt },
    });
  }
}

/** With the date, since it can wait for days until somebody holds the role. */
function textOf({ name, note, setAt, dueAt }: Timer, project: string): string {
  const at = new Date(dueAt).toISOString();
  return `[Timer: ${name}] Due ${at.slice(0, 10)} ${at.slice(11, 16)} UTC, set ${ago((dueAt - setAt) / MINUTE)} before, for the orchestrator of ${inline(project)}.\n${note}`;
}
