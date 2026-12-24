// What ono-web shows. Every snapshot is complete, so a viewer replaces what it had.
import type {
  Clear, EndReason, Harness, Host, Mail, Placement, Role, Session, State, StopResult, Unresolved,
} from "ono-otp/contract";
import { readLabel } from "ono-otp/label";
import { adoptable, sessionStatus } from "ono-otp/queries";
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

/** key goes back in the answer, with action: read, resend or release. */
export type UnresolvedView = MailView & { key: Unresolved; agentId: string; startedAt: number };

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
};

export type StopView = { session: string; agentId: string; turn: string; requestedAt: number; result: StopResult | null };

export type MailView = {
  message: string;
  text: string;
  createdAt: number;
  from: { type: "prompt" } | { type: "signal"; worker: string; kind: "completed" | "failed" | "blocked" };
};

export function view(state: State, questions: readonly Question[]): View {
  const address = (id: string) => {
    const host = state.sessions.get(id)?.host;
    return host === undefined ? id : `${host}:${id}`;
  };
  const sessions = [...state.sessions.values()].filter(({ archived }) => !archived);
  return {
    revision: state.revision,
    hosts: [...state.hosts.values()].map(({ id, online }) => ({ id, online })),
    projects: [...state.projects.values()].map(({ orchestrator, ...project }) => ({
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
    unresolved: state.unresolved.map(({ key, mail, startedAt }) =>
      ({ key, agentId: address(key.session), startedAt, ...mailView(mail) })),
    uncleared: [...state.sessions.values()].flatMap(session => unclearedView(state, session)),
    stops: state.stops.filter(({ stop, result }) =>
      result !== "already_over" && state.sessions.get(stop.session)?.activeTurn === stop.turn,
    ).map(({ stop, requestedAt, result }) => ({ ...stop, agentId: address(stop.session), requestedAt, result })),
    retained: state.retained.map(({ mail, expiresAt }) => ({ ...mailView(mail), expiresAt })),
  };
}

function mailView({ message, text, createdAt, source }: Mail): MailView {
  return { message, text, createdAt, from: source.type === "prompt" ? { type: "prompt" }
    : { type: "signal", worker: source.worker, kind: source.kind } };
}

function unclearedView(state: State, { id, host }: Session): UnclearedView[] {
  const holds = state.uncleared.filter(({ key }) => key.session === id);
  const [first, second] = holds;
  if (!first) return [];
  // At most one attempt and one hold. One clear names both.
  const clear: Clear = second ? { ...first.key, ...second.key } : first.key;
  return [{
    session: id, agentId: `${host}:${id}`, states: holds.map(hold => hold.state), clear,
    clearing: state.pendingClears.some(other => other.session === id),
  }];
}

function questionView({ request, host, askedAt, command: { args } }: Question): QuestionView {
  const base = {
    request, host, askedAt, session: args.sessionId ?? null, title: args.title ?? null, message: args.message,
  };
  return args.mode === "url" ? { ...base, mode: "url", url: args.url }
    : { ...base, mode: "form", requestedSchema: args.requestedSchema ?? null };
}
