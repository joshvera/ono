// What ono-web shows. Every snapshot is complete, so a viewer replaces what it had.
import type {
  Clear, EndReason, Harness, Host, Mail, Placement, Role, Sent, Session, SignalKind, State, StopResult, Unresolved,
} from "ono-otp/contract";
import { readLabel } from "ono-otp/label";
import { adoptable, sessionStatus, waitsFor } from "ono-otp/queries";
import type { SessionStatus } from "ono-otp/queries";
import type { Question } from "#worker/questions";

export type View = {
  /** The revision that projects_* tools take, to refuse a change based on an old view. */
  revision: number;
  hosts: readonly Pick<Host, "id" | "online">[];
  projects: readonly ProjectView[];
  /** Without archived ones. Oldest first. */
  sessions: readonly SessionView[];
  /** Agents that a person started and nobody has adopted. Take one with the tool agents_adopt. */
  adoptable: readonly AdoptableView[];
  /** Something in a tab waits for a person. Answer it in that tab. */
  approvals: readonly ApprovalView[];
  /** Questions from elicitation_create. Answer with POST /api/questions/<request>. */
  questions: readonly QuestionView[];
  /** Nobody knows whether the agent got these. Answer with POST /api/settle. */
  unresolved: readonly UnresolvedView[];
  /** Tabs that take no prompt until a person has looked. Answer with POST /api/clear. */
  uncleared: readonly UnclearedView[];
  /** Tabs that keep mail waiting. After a minute, show it. Nothing here can be answered. */
  waits: readonly WaitView[];
  /** Stops whose turn has not ended. After ten seconds, show that the stop did not work. */
  stops: readonly StopView[];
  /** Mail nobody is left to receive. Kept to read until expiresAt. */
  retained: readonly (MailView & { expiresAt: number })[];
};

export type ProjectView = {
  id: string;
  name: string;
  icon: string;
  instructions: string;
  pinned: boolean;
  archived: boolean;
  harness: Harness | null;
  placement: Placement | null;
  /** The session that has the role. Null is vacant: the project needs a person to choose one. */
  orchestrator: string | null;
  /** Why the last orchestrator lost the role. Null if there never was one, or if there is one now. */
  vacancyReason: EndReason | "moved" | null;
  /** Messages that wait for the role. */
  waiting: number;
};

export type SessionView = {
  id: string;
  /** <host>:<id>, as the MCP tools take it. */
  agentId: string;
  host: string;
  name: string;
  emoji: string;
  harness: Harness;
  workspace: string;
  placement: Placement | null;
  status: SessionStatus;
  role: Role;
  projectId: string | null;
  createdAt: number;
  resumedFrom: string | null;
  /** The open turn, if one is known. */
  turn: string | null;
  /** Subagents still running, of turns that are over. */
  subagents: number;
  ended: { reason: EndReason; stranded: boolean } | null;
  /** Messages that wait for this session itself, not for its role. */
  waiting: number;
};

export type AdoptableView = {
  /** <host>:<id>, as agents_adopt takes it. */
  agentId: string;
  host: string;
  harness: Harness;
  /** Null if the machine does not know the folder. */
  workspace: string | null;
  /** What the tab is called. Empty if nobody named it. */
  name: string;
  emoji: string;
};

export type ApprovalView = { session: string; agentId: string; /** Null is the agent itself. */ record: string | null; on: string; eventId: string };

export type QuestionView = {
  request: string; host: string; session: string | null; askedAt: number; title: string | null; message: string;
} & ({ mode: "form"; requestedSchema: Record<string, unknown> | null } | { mode: "url"; url: string });

/** key and seen go back in the answer, with action: read, resend or release. */
export type UnresolvedView = MailView & {
  key: Unresolved; agentId: string; startedAt: number;
  /** The sequence number of the session's last event in this view. */
  seen: number;
  /** A turn has started or ended in the tab since, so the agent may have got the message. */
  hasTurnSince: boolean;
};

export type UnclearedView = {
  session: string;
  agentId: string;
  /**
   * dirty: our text may still be in the composer. submitted: the agent took a prompt but shows no turn; a
   * problem only if it lasts longer than a minute. held: an interrupted prompt may be back in the composer.
   */
  states: readonly ("dirty" | "submitted" | "held")[];
  /** The body for POST /api/clear, once the person has said that the composer is empty and no turn is starting. */
  clear: Clear;
  /** A clear is on its way to the host. */
  clearing: boolean;
  /** The last clear could not empty the composer. */
  failed: boolean;
};

export type WaitView = {
  session: string;
  agentId: string;
  /**
   * composer: the composer is not empty, or onod cannot read it, so nothing is typed. typing: a message was
   * typed or is about to be, and waits for the agent.
   */
  reason: "composer" | "typing";
  since: number;
};

export type StopView = { session: string; agentId: string; turn: string; requestedAt: number; result: StopResult | null };

export type MailView = {
  message: string;
  text: string;
  createdAt: number;
  from: { type: "prompt" } | { type: "signal"; worker: string; kind: SignalKind }
    /** A timer of the project that was due. */
    | { type: "timer"; name: string }
    /** One message with the signals of several workers. */
    | { type: "wake"; workers: readonly string[] };
};

const addressIn = (state: State) => (id: string): string => {
  const host = state.sessions.get(id)?.host;
  return host === undefined ? id : `${host}:${id}`;
};

/** What a person has to decide about one session, as the whole view shows it. */
export const unresolvedOf = (state: State, session: string): readonly UnresolvedView[] =>
  state.unresolved.filter(({ key }) => key.session === session).map(pending => unresolvedView(state, pending, addressIn(state)));

export function view(state: State, questions: readonly Question[]): View {
  const address = addressIn(state);
  const sessions = [...state.sessions.values()].filter(({ archived }) => !archived);
  return {
    revision: state.revision,
    hosts: [...state.hosts.values()].map(({ id, online }) => ({ id, online })),
    projects: [...state.projects.values()].map(({
      orchestrator, silentAfterMinutes: _limit, orchestratorInstructions: _orchestrators, workerInstructions: _workers, ...project
    }) => ({
      ...project,
      orchestrator: orchestrator === "vacant" ? null : orchestrator.session,
      waiting: state.mailbox.filter(({ target }) => "orchestratorOf" in target && target.orchestratorOf === project.id).length,
    })),
    sessions: sessions.map(session => ({
      id: session.id, agentId: address(session.id), host: session.host, name: session.name, emoji: session.emoji,
      harness: session.harness, workspace: session.workspace, placement: session.placement, status: sessionStatus(session),
      role: session.assignment.role, projectId: session.assignment.projectId, createdAt: session.createdAt,
      resumedFrom: session.resumedFrom, turn: session.activeTurn,
      subagents: [...session.awaitingSubagents.values()].reduce((sum, left) => sum + left, 0),
      ended: session.ended && { reason: session.ended.reason, stranded: session.ended.stranded },
      waiting: state.mailbox.filter(({ target }) => "session" in target && target.session === session.id).length,
    })),
    adoptable: adoptable(state).flatMap(({ host, agents }) => agents.map(({ session, harness, workspace, label }) =>
      ({ agentId: `${host}:${session}`, host, harness, workspace, ...readLabel(label) }))),
    // Also of archived sessions: one being deleted can still ask.
    approvals: [...state.sessions.values()].flatMap(({ id, blocks }) =>
      [...blocks].map(([record, { on, eventId }]) => ({ session: id, agentId: address(id), record, on, eventId }))),
    questions: questions.map(questionView),
    unresolved: state.unresolved.map(pending => unresolvedView(state, pending, address)),
    uncleared: [...state.sessions.values()].flatMap(session => unclearedView(state, session)),
    waits: [...state.sessions.values()].flatMap(session => waitView(state, session)),
    stops: state.stops.filter(({ stop, result }) =>
      result !== "already_over" && state.sessions.get(stop.session)?.activeTurn === stop.turn,
    ).map(({ stop, requestedAt, result }) => ({ ...stop, agentId: address(stop.session), requestedAt, result })),
    retained: state.retained.map(({ mail, expiresAt }) => ({ ...mailView(mail), expiresAt })),
  };
}

function mailView({ message, text, createdAt, source }: Mail | Sent): MailView {
  return { message, text, createdAt, from: fromView(source) };
}

function fromView(source: (Mail | Sent)["source"]): MailView["from"] {
  switch (source.type) {
    case "prompt": return { type: source.type };
    case "timer": return { type: source.type, name: source.name };
    case "signal": return { type: source.type, worker: source.worker, kind: source.kind };
    case "wake": return { type: source.type, workers: source.workers };
  }
}

function unresolvedView(
  state: State, { key, mail, startedAt, sequence }: State["unresolved"][number], address: (id: string) => string,
): UnresolvedView {
  const session = state.sessions.get(key.session);
  // A message that was sent again counts from what the person saw then, if that was earlier.
  const from = Math.min(sequence ?? Infinity, mail.seen?.session === key.session ? mail.seen.sequence : Infinity);
  return {
    key, agentId: address(key.session), startedAt, seen: session?.sequence ?? 0,
    hasTurnSince: (session?.lastTurn ?? 0) > from, ...mailView(mail),
  };
}

function waitView(state: State, { id, host }: Session): WaitView[] {
  if (!waitsFor(state, id)) return [];
  const agentId = `${host}:${id}`;
  const refused = state.refusals.get(id);
  if (refused !== undefined) return [{ session: id, agentId, reason: "composer", since: refused }];
  const typing = state.inFlight.flatMap(({ key, typingSince }) => key.session === id ? typingSince ?? [] : []);
  return typing.length === 0 ? [] : [{ session: id, agentId, reason: "typing", since: Math.min(...typing) }];
}

function unclearedView(state: State, { id, host }: Session): UnclearedView[] {
  const holds = state.uncleared.filter(({ key }) => key.session === id);
  const [first, second] = holds;
  if (!first) return [];
  // An older onod does not know the state, and frees a dirty tab without deleting anything.
  const isRecovering = state.hosts.get(host)?.features?.includes("recovery") === true;
  // At most one attempt and one hold. One clear names both.
  const keys = [first, second].map(hold => hold && (hold.state === "held" || !isRecovering
    ? hold.key : { ...hold.key, state: hold.state }));
  const clear: Clear = { ...first.key, ...keys[0], ...keys[1] };
  const failed = state.failedClears.get(id);
  const clearing = state.pendingClears.some(other => other.session === id);
  return [{
    session: id, agentId: `${host}:${id}`, states: holds.map(hold => hold.state), clear,
    clearing,
    failed: !clearing && holds.some(({ state, key }) => state === "dirty" && key.attempt === failed),
  }];
}

function questionView({ request, host, askedAt, command: { args } }: Question): QuestionView {
  const base = {
    request, host, askedAt, session: args.sessionId ?? null, title: args.title ?? null, message: args.message,
  };
  return args.mode === "url" ? { ...base, mode: "url", url: args.url }
    : { ...base, mode: "form", requestedSchema: args.requestedSchema ?? null };
}
