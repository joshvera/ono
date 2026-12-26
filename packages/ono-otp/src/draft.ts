import type { ContractError, Effect, HostFeature, Project, Session, SettleAction, State, SubmissionStatus, CommandResponse, Unresolved } from "./contract";
import { labelOf } from "#otp/label";

export type Pending = State["inFlight"][number];
export type Sent = Pending["mail"];
export type Queued = State["mailbox"][number];
export type Mail = State["retained"][number]["mail"];
export type Target = Mail["target"];
// A refused input changes nothing. transition discards the draft.
export type Refusal = ContractError | undefined;

type Mutable<T> = { -readonly [K in keyof T]: T[K] };

export const DAY = 86_400_000;

export const notFound = (
  resource: Extract<ContractError, { code: "not_found" }>["resource"], id: string,
): ContractError => ({ code: "not_found", resource, id });

export const invalid = (field: string, reason: string): ContractError =>
  ({ code: "invalid_argument", field, reason });

/** Names that differ only in case or Unicode form are the same. */
export const nameKey = (name: string) => name.normalize("NFC").toLowerCase();

export const submissionKey = (agentId: string, requestId: string) =>
  `prompt.${JSON.stringify([agentId, requestId])}`;

export const sameKey = (a: Unresolved, b: Unresolved) =>
  a.message === b.message && a.session === b.session && a.attempt === b.attempt;

export const sameTarget = (a: Target, b: Target) =>
  "session" in a ? "session" in b && a.session === b.session
    : "orchestratorOf" in b && a.orchestratorOf === b.orchestratorOf;

export const without = <K, V>(map: ReadonlyMap<K, V>, key: K): ReadonlyMap<K, V> => {
  const next = new Map(map);
  next.delete(key);
  return next;
};

/** The live session a target means now, or null while nobody can take its mail. */
export function recipient(state: Pick<State, "projects" | "sessions">, target: Target): string | null {
  let id: string;
  if ("session" in target) id = target.session;
  else {
    const orchestrator = state.projects.get(target.orchestratorOf)?.orchestrator ?? "vacant";
    if (orchestrator === "vacant") return null;
    id = orchestrator.session;
  }
  const session = state.sessions.get(id);
  return session && !session.ended ? id : null;
}

/** One transition's copy of the state. Collections are replaced, never changed in place. */
export class Draft {
  readonly next: Mutable<State>;
  response?: CommandResponse;
  readonly effects: Effect[] = [];
  /** Sessions whose attempts without a final answer are asked about again. */
  readonly retries = new Set<string>();
  /** A wake-up that the state alone does not imply. */
  wakeAt: number | null = null;
  readonly before: State;
  readonly now: number;
  readonly mailboxLimit: number;
  private readonly inputId: string;
  private ids = 0;

  constructor(before: State, context: { now: number; inputId: string; mailboxLimit: number }) {
    this.before = before;
    this.next = { ...before };
    this.now = context.now;
    this.inputId = context.inputId;
    this.mailboxLimit = context.mailboxLimit;
  }

  /** Same input ID, same IDs, so replaying an input after a crash allocates nothing new. */
  id(kind: "session" | "project" | "supervision" | "attempt" | "request" | "wake" | "timer"): string {
    return `${this.inputId}.${kind}.${this.ids++}`;
  }

  session(id: string, patch: Partial<Session>): void {
    const old = this.next.sessions.get(id);
    if (old && patch.archived !== undefined && old.archived !== patch.archived) {
      this.next.revision = this.before.revision + 1;
    }
    if (old) this.next.sessions = new Map(this.next.sessions).set(id, { ...old, ...patch });
  }

  project(id: string, patch: Partial<Project>): void {
    const old = this.next.projects.get(id);
    if (old) this.next.projects = new Map(this.next.projects).set(id, { ...old, ...patch });
  }

  submission(mail: Mail | Sent, status: SubmissionStatus): void {
    if (mail.source.type !== "prompt") return;
    const { agentId, requestId, digest } = mail.source;
    const delivery = this.next.submissions.get(mail.message)?.delivery ?? mail.delivery;
    this.next.submissions = new Map(this.next.submissions).set(mail.message, {
      id: requestId, quiet: mail.source.quiet ?? false, agentId, requestId, digest, delivery, createdAt: mail.createdAt, updatedAt: this.now, ...status,
    });
  }

  online(session: string): boolean {
    const host = this.next.sessions.get(session)?.host;
    return host !== undefined && this.next.hosts.get(host)?.online === true;
  }

  /** Whether the onod of this session has said that it knows this. */
  knows(session: string, feature: HostFeature): boolean {
    const host = this.next.sessions.get(session)?.host;
    return host !== undefined && this.next.hosts.get(host)?.features?.includes(feature) === true;
  }

  /** Dropped while the host is offline. Reconnecting sends everything still pending. */
  send(session: string, effect: Effect): void {
    if (this.online(session)) this.effects.push(effect);
  }

  /** Repeated until onod has answered. */
  settle(key: Unresolved, action: SettleAction): void {
    const settle = { ...key, action };
    this.next.pendingSettles = [...this.next.pendingSettles.filter(other => !sameKey(other, key)), settle];
    this.send(key.session, { type: "settle", settle });
  }

  /** Tells onod what its tab is to be called. An older onod would not know what to do with it. */
  name(id: string): void {
    const session = this.next.sessions.get(id);
    if (!session || this.next.hosts.get(session.host)?.features?.includes("names") !== true) return;
    this.send(id, { type: "name", session: id, label: labelOf(session), taken: session.renamesTaken });
  }

  /**
   * The revision rises with every step that changes it, and the new assignment goes out before any prompt. If a step changes it twice, only the
   * last one is sent, in the place of the first: onod can open the tab, or the connection break, before a second one comes.
   */
  assign(id: string, patch: Partial<Omit<Session["assignment"], "revision">>): void {
    const session = this.next.sessions.get(id);
    if (!session) return;
    const revision = (this.before.sessions.get(id)?.assignment.revision ?? 0) + 1;
    const assignment = { ...session.assignment, ...patch, revision };
    this.session(id, { assignment });
    if (session.ended) return;
    const effect: Effect = { type: "assign", session: id, assignment };
    const earlier = this.effects.findIndex(sent => sent.type === "assign" && sent.session === id);
    if (earlier < 0) this.send(id, effect);
    else this.effects[earlier] = effect;
  }
}

