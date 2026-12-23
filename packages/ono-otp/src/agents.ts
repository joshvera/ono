import type {
  Command, Commands, HostCommand, MonitorOptions, Opening, Placement, Project, Requested, Session,
} from "./contract";
import { submissionKey, invalid, notFound, recipient, type Draft, type Mail, type Refusal, type Signal, type Target } from "#otp/draft";
import { erase, requestStop } from "#otp/host";
import { deliver, forget, isFull, place } from "#otp/mailbox";
import { isCoordinator, supervise, superviseByRole, unsupervise } from "#otp/roles";

type Args<K extends keyof Commands> = Commands[K]["args"];

const live = (draft: Draft, id: string): Session | Refusal => {
  const session = draft.next.sessions.get(id);
  if (!session) return notFound("session", id);
  return session.ended ? { code: "session_ended", session: id } : session;
};
const isRefusal = (value: Session | Refusal): value is Refusal => value === undefined || "code" in value;

const hostOf = (workspace: string) => /^file:\/\/([^/]+)\//.exec(workspace)?.[1];

function command(draft: Draft, effect: HostCommand): void {
  draft.next.pendingHostCommands = new Map(draft.next.pendingHostCommands).set(effect.request, { ...effect, confirmed: false });
  draft.send(effect.session, effect);
}

// ─── Opening ─────────────────────────────────────────────────────────────────

/** An explicit placement, then the project's default, then a group named after the project. */
export function placementOf(asked: Placement | null | undefined, project: Project | null): Placement | null {
  return asked ?? project?.placement ?? (project ? { group: project.name } : null);
}

type Plan = Pick<Session, "harness" | "workspace" | "name" | "emoji" | "placement" | "resumedFrom" | "requested">;

function open(draft: Draft, plan: Plan, project: Project | null, opening: Opening): string | Refusal {
  const host = hostOf(plan.workspace);
  if (!host) return invalid("workspace", "Expected file://<host>/<path>.");
  const known = draft.next.hosts.get(host);
  if (!known) return notFound("host", host);
  if (!known.online) return { code: "unavailable", reason: `Host ${host} is offline.` };
  if (plan.requested.effort !== null && !known.features?.includes("effort")) {
    return { code: "unsupported", reason: `The onod on ${host} is too old to set an effort. Update ono on that machine.` };
  }
  const id = draft.id("session");
  draft.next.sessions = new Map(draft.next.sessions).set(id, {
    ...plan, id, host, createdAt: draft.now, sequence: 0, ready: false, activeTurn: null, awaitingSubagents: new Map(),
    blocks: new Map(), ended: null, archived: false,
    assignment: { role: "worker", projectId: null, projectName: null, instructions: "", revision: 0 },
  });
  draft.next.revision += 1;
  draft.assign(id, project
    ? { projectId: project.id, projectName: project.name, instructions: project.instructions } : {});
  command(draft, {
    type: "host_command", request: draft.id("request"), host, session: id, command: opening,
    harness: plan.harness, workspace: plan.workspace, placement: plan.placement, resumedFrom: plan.resumedFrom,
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
  const harness = args.harness ?? resumed?.harness ?? project?.harness;
  if (!harness) return invalid("harness", "Neither the request nor the project names a harness.");
  const workspace = args.workspace ?? resumed?.workspace;
  if (!workspace) return invalid("workspace", "Expected file://<host>/<path>.");
  const requested: Requested = { model: args.model ?? null, effort: args.effort ?? null };
  if (args.sessionId !== undefined && losesModel(harness, requested)) {
    return invalid("model", "Codex would forget the conversation's model. Give a model together with effort.");
  }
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
    : args.supervisor === undefined && project ? { coordinatorOf: project.id } : null;
  if (target) supervise(draft, id, target, monitor(args.superviseOn, args.superviseOnce, args.superviseDelivery));
  return undefined;
}

/** Codex goes back to the model in its configuration file if it resumes with only an effort. */
const losesModel = (harness: Session["harness"], { model, effort }: Requested) =>
  harness === "codex" && model === null && effort !== null;

/** A new session on the same conversation. It keeps the project and never the role. */
export function wake(draft: Draft, opening: Extract<Command, { name: "agents_wake" }>): Refusal {
  const { agentId } = opening.args;
  const old = draft.next.sessions.get(agentId);
  if (!old) return notFound("session", agentId);
  const isOpen = [...draft.next.sessions.values()].some(({ resumedFrom, ended }) => resumedFrom === agentId && !ended);
  if (!old.ended || isOpen) return undefined;
  const project = old.assignment.projectId === null ? null
    : draft.next.projects.get(old.assignment.projectId) ?? null;
  const { harness, workspace, name, emoji, placement } = old;
  // The new session must not claim an effort that its agent was not given.
  const requested = losesModel(harness, old.requested) ? { model: null, effort: null } : old.requested;
  const id = open(draft, { harness, workspace, name, emoji, placement, resumedFrom: agentId, requested }, project,
    { name: opening.name, args: { agentId, ...requested } });
  if (typeof id !== "string") return id;
  if (project) superviseByRole(draft, id, project.id);
  return undefined;
}

export function update(draft: Draft, { agentId, ...fields }: Args<"agents_update">): Refusal {
  if (!draft.next.sessions.has(agentId)) return notFound("session", agentId);
  draft.session(agentId, fields);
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
  if (isCoordinator(draft, agentId)) return { code: "coordinator_protected", session: agentId };
  if (session.ended) {
    if (mode === "erase") erase(draft, agentId);
    else draft.session(agentId, { archived: true });
    return undefined;
  }
  if (!draft.online(agentId)) return { code: "host_offline", session: agentId };
  // It ends when onod says so. Its last signals still arrive.
  draft.session(agentId, { archived: true });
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
  // The coordinator's mail belongs to the role. Only an immediate turn is for this session alone.
  const target = project && delivery !== "turn" && isCoordinator(draft, agentId)
    ? { coordinatorOf: project } : { session: agentId };
  const mail: Mail = {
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
  if (delivery === "interrupt" && session.activeTurn !== null) {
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
  if (isOver) return undefined;
  if (!draft.online(session)) return { code: "host_offline", session };
  requestStop(draft, { session, turn });
  return undefined;
}

// ─── Supervision ─────────────────────────────────────────────────────────────

function monitor(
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
