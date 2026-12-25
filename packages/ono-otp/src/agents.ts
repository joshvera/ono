import type {
  Command, Commands, HostCommand, MonitorOptions, Opening, Placement, Project, Requested, Session, Signal,
} from "./contract";
import { labelOf } from "#otp/label";
import { submissionKey, invalid, notFound, recipient, type Draft, type Mail, type Refusal, type Sent, type Target } from "#otp/draft";
import { erase, requestStop, understands } from "#otp/host";
import { deliver, forget, isFull, place } from "#otp/mailbox";
import { isOrchestrator, supervise, superviseByRole, unsupervise } from "#otp/roles";
import * as silence from "#otp/silence";

type Args<K extends keyof Commands> = Commands[K]["args"];

export const live = (draft: Draft, id: string): Session | Refusal => {
  const session = draft.next.sessions.get(id);
  if (!session) return notFound("session", id);
  return session.ended ? { code: "session_ended", session: id } : session;
};
export const isRefusal = (value: Session | Refusal): value is Refusal => value === undefined || "code" in value;

const hostOf = (workspace: string) => /^file:\/\/([^/]+)\//.exec(workspace)?.[1];

export function command(draft: Draft, effect: HostCommand): void {
  draft.next.pendingHostCommands = new Map(draft.next.pendingHostCommands).set(effect.request, { ...effect, confirmed: false });
  draft.send(effect.session, effect);
}

// ─── Opening ─────────────────────────────────────────────────────────────────

/** An explicit placement, then the project's default, then a group named after the project. */
export function placementOf(asked: Placement | null | undefined, project: Project | null): Placement | null {
  return asked ?? project?.placement ?? (project ? { group: project.name } : null);
}

type Plan = Pick<Session, "harness" | "workspace" | "name" | "emoji" | "placement" | "resumedFrom" | "requested">;

/** Its harness may have run with other settings than ono's own, and the conversation is only there. */
const cannotResume = ({ adoption }: Session): Refusal => (adoption === null ? undefined
  : { code: "unsupported", reason: "A person started this agent, so ono does not know where its conversation is. Resume it by hand and adopt it again." });

function open(draft: Draft, plan: Plan, project: Project | null, opening: Opening): string | Refusal {
  const host = hostOf(plan.workspace);
  if (!host) return invalid("workspace", "Expected file://<host>/<path>.");
  const known = draft.next.hosts.get(host);
  if (!known) return notFound("host", host);
  if (!known.online) return { code: "unavailable", reason: `Host ${host} is offline.` };
  if (!understands(known, opening)) {
    const what = opening.name === "agents_wake" ? "pass a model or an effort on a wake" : "set an effort";
    return { code: "unsupported", reason: `The onod on ${host} is too old to ${what}. Update ono on that machine.` };
  }
  const id = draft.id("session");
  draft.next.sessions = new Map(draft.next.sessions).set(id, {
    ...plan, id, host, createdAt: draft.now, sequence: 0, ready: false, activeTurn: null, awaitingSubagents: new Map(),
    blocks: new Map(), ended: null, archived: false, renamesTaken: 0, adoption: null,
    assignment: { role: "worker", projectId: null, projectName: null, instructions: "", revision: 0 },
  });
  draft.next.revision += 1;
  draft.assign(id, project
    ? { projectId: project.id, projectName: project.name, instructions: project.instructions } : {});
  command(draft, {
    type: "host_command", request: draft.id("request"), host, session: id, command: opening,
    harness: plan.harness, workspace: plan.workspace, placement: plan.placement, resumedFrom: plan.resumedFrom,
    label: labelOf(plan),
  });
  return id;
}

export function create(draft: Draft, opening: Extract<Command, { name: "agents_create" }>): Refusal {
  const { args } = opening;
  const previous = draft.next.creations.get(args.idempotencyKey);
  if (previous) {
    if (previous.digest !== args.digest) return { code: "idempotencyConflict" };
    const session = draft.next.sessions.get(previous.session);
    if (!session) return notFound("session", previous.session);
    draft.response = { session, created: false };
    return undefined;
  }
  const project = args.projectId === undefined ? null : draft.next.projects.get(args.projectId);
  if (project === undefined) return notFound("project", args.projectId ?? "");
  if (project?.archived) return { code: "archived" };
  const resumed = args.sessionId === undefined ? undefined : draft.next.sessions.get(args.sessionId);
  const refusal = resumed && cannotResume(resumed);
  if (refusal) return refusal;
  const harness = args.harness ?? resumed?.harness ?? project?.harness;
  if (!harness) return invalid("harness", "Neither the request nor the project names a harness.");
  const workspace = args.workspace ?? resumed?.workspace;
  if (!workspace) return invalid("workspace", "Expected file://<host>/<path>.");
  const requested: Requested = { model: args.model ?? null, effort: args.effort ?? null };
  if (typeof args.supervisor === "string") {
    const supervisor = live(draft, args.supervisor);
    if (isRefusal(supervisor)) return supervisor;
  }
  const id = open(draft, {
    harness, workspace, name: args.name ?? "", emoji: args.emoji ?? "",
    placement: placementOf(args.placement, project), resumedFrom: args.sessionId ?? null, requested,
  }, project, opening);
  if (typeof id !== "string") return id;
  draft.next.creations = new Map(draft.next.creations).set(args.idempotencyKey, { session: id, digest: args.digest });
  const session = draft.next.sessions.get(id);
  if (session) draft.response = { session, created: true };
  // Registered with the session, so no event can come before its supervisor.
  const target: Target | null = typeof args.supervisor === "string" ? { session: args.supervisor }
    : args.supervisor === undefined && project ? { orchestratorOf: project.id } : null;
  if (target) supervise(draft, id, target, monitor(args.superviseOn, args.superviseOnce, args.superviseDelivery));
  return undefined;
}

/** A new session on the same conversation. It keeps the project and never the role. */
export function wake(draft: Draft, opening: Extract<Command, { name: "agents_wake" }>): Refusal {
  const { agentId } = opening.args;
  const old = draft.next.sessions.get(agentId);
  if (!old) return notFound("session", agentId);
  const refusal = cannotResume(old);
  if (refusal) return refusal;
  const isOpen = [...draft.next.sessions.values()].some(({ resumedFrom, ended }) => resumedFrom === agentId && !ended);
  if (!old.ended || isOpen) return undefined;
  const project = old.assignment.projectId === null ? null
    : draft.next.projects.get(old.assignment.projectId) ?? null;
  const { harness, workspace, name, emoji, placement, requested } = old;
  const id = open(draft, { harness, workspace, name, emoji, placement, resumedFrom: agentId, requested }, project,
    { name: opening.name, args: { agentId, ...requested } });
  if (typeof id !== "string") return id;
  if (project) superviseByRole(draft, id, project.id);
  return undefined;
}

export function update(draft: Draft, { agentId, ...fields }: Args<"agents_update">): Refusal {
  const session = draft.next.sessions.get(agentId);
  if (!session) return notFound("session", agentId);
  draft.session(agentId, fields);
  // The tab of an agent that has ended keeps the label it had.
  if (!session.ended) draft.name(agentId);
  return undefined;
}

export function configure(draft: Draft, request: Extract<Command, { name: "agents_configure" }>): Refusal {
  const session = live(draft, request.args.agentId);
  if (isRefusal(session)) return session;
  if (!draft.online(session.id)) return { code: "host_offline", session: session.id };
  command(draft, {
    type: "host_command", request: draft.id("request"), host: session.host, session: session.id, command: request,
  });
  return undefined;
}

export function remove(draft: Draft, request: Extract<Command, { name: "agents_delete" }>): Refusal {
  const { agentId, mode, projectId } = request.args;
  const session = draft.next.sessions.get(agentId);
  if (!session) return notFound("session", agentId);
  if (projectId !== undefined && session.assignment.projectId !== projectId) {
    return { code: "forbidden" };
  }
  if (isOrchestrator(draft, agentId)) return { code: "orchestrator_protected", session: agentId };
  if (session.ended) {
    if (mode === "erase") erase(draft, agentId);
    else draft.session(agentId, { archived: true });
    return undefined;
  }
  if (session.adoption !== null) {
    return { code: "unsupported", reason: "A person started this agent in a tab of their own, which ono does not close. Delete the agent once it has ended." };
  }
  if (!draft.online(agentId)) return { code: "host_offline", session: agentId };
  // It ends when onod says so. Its last signals still arrive.
  draft.session(agentId, { archived: true });
  silence.over(draft, agentId);
  command(draft, {
    type: "host_command", request: draft.id("request"), host: session.host, session: agentId, command: request,
  });
  return undefined;
}

// ─── Prompting and stopping ──────────────────────────────────────────────────

export function prompt(draft: Draft, args: Args<"agents_prompt">): Refusal {
  const { agentId, requestId, text, delivery = "followUp" } = args;
  const message = submissionKey(agentId, requestId);
  const previous = draft.next.submissions.get(message);
  if (previous) {
    if (previous.digest !== args.digest) return { code: "idempotencyConflict" };
    return undefined;
  }
  const session = live(draft, agentId);
  if (isRefusal(session)) return session;
  const project = session.assignment.projectId;
  // The orchestrator's mail belongs to the role. Only an immediate turn is for this session alone.
  const target = project && delivery !== "turn" && isOrchestrator(draft, agentId)
    ? { orchestratorOf: project } : { session: agentId };
  const mail: Mail & Sent = {
    delivery, message, target, text, createdAt: draft.now,
    source: { type: "prompt", quiet: args.quiet ?? false, agentId, requestId, digest: args.digest },
  };
  if (delivery === "turn") {
    if (!draft.online(agentId)) return { code: "host_offline", session: agentId };
    draft.submission(mail, { status: "queued" });
    deliver(draft, mail, agentId);
    return undefined;
  }
  if (isFull(draft, target)) return { code: "mailbox_full", target };
  if (delivery === "interrupt" && session.activeTurn !== null && !session.ready) {
    requestStop(draft, { session: agentId, turn: session.activeTurn });
  }
  place(draft, mail);
  return undefined;
}

export function cancel(draft: Draft, { agentId, submissionId }: Args<"agents_cancel">): Refusal {
  if (submissionId === undefined) {
    const session = live(draft, agentId);
    if (isRefusal(session)) return session;
    return session.activeTurn === null ? undefined : stop(draft, agentId, session.activeTurn);
  }
  const message = submissionKey(agentId, submissionId);
  const submission = draft.next.submissions.get(message);
  if (!submission) return notFound("submission", submissionId);
  if (submission.status === "queued") {
    const mail = draft.next.mailbox.find(item => item.message === message);
    // An attempt without a final answer may be in the composer. Taking it back would be a guess.
    if (!mail || draft.next.inFlight.some(({ key }) => key.message === mail.message)) return undefined;
    forget(draft, mail.message);
    draft.submission(mail, { status: "cancelled" });
    return undefined;
  }
  // Without a link nothing is pressed: the turn that is open now may be another one.
  if (submission.status !== "delivered" || submission.turn === null) return undefined;
  if (submission.outcome !== null) return undefined;
  return stop(draft, submission.key.session, submission.turn);
}

function stop(draft: Draft, session: string, turn: string): Refusal {
  if (recipient(draft.next, { session }) === null) return undefined;
  const isOver = draft.next.stops.some(({ stop: other, result }) =>
    other.session === session && other.turn === turn && result === "already_over");
  // Beside its background jobs a turn stays open although nothing runs that Esc could stop.
  const known = draft.next.sessions.get(session);
  const rests = known?.ready === true && known.activeTurn === turn;
  if (isOver || rests) return undefined;
  if (!draft.online(session)) return { code: "host_offline", session };
  requestStop(draft, { session, turn });
  return undefined;
}

// ─── Supervision ─────────────────────────────────────────────────────────────

export function monitor(
  on: readonly Signal[] | undefined, once: boolean | undefined, delivery: "followUp" | "steer" | undefined,
): MonitorOptions {
  return { ...(on?.length ? { on } : {}), ...(once ? { once } : {}), ...(delivery ? { delivery } : {}) };
}

export function watch(draft: Draft, args: Args<"agents_supervise">): Refusal {
  const { supervisor, worker, on, once, delivery } = args;
  if (supervisor === worker) return invalid("supervisor", "An agent cannot supervise itself.");
  for (const id of [supervisor, worker]) {
    const session = live(draft, id);
    if (isRefusal(session)) return session;
  }
  draft.response = supervise(draft, worker, { session: supervisor }, monitor(on, once, delivery));
  return undefined;
}

export function unwatch(draft: Draft, { supervisionId, supervisor, worker }: Args<"agents_unsupervise">): Refusal {
  if (supervisionId === undefined && supervisor === undefined && worker === undefined) {
    return invalid("supervisionId", "Name a supervision, a supervisor or a worker.");
  }
  if (supervisionId !== undefined && !draft.next.supervisions.has(supervisionId)) {
    return notFound("supervision", supervisionId);
  }
  const { next } = draft;
  const count = next.supervisions.size;
  unsupervise(draft, supervision => (supervisionId ?? supervision.id) === supervision.id
    && (worker ?? supervision.worker) === supervision.worker
    && (supervisor === undefined || recipient(next, supervision.target) === supervisor));
  draft.response = { removed: next.supervisions.size < count };
  return undefined;
}
