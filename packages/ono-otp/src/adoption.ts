// Taking over an agent that a person has started (RFD 0003, section 1). An adoption names an agent and
// not a tab: the session that onod gave it stands for its process.
import type { Commands, Project, Session, Supervision } from "./contract";
import { command, isRefusal, live, monitor } from "#otp/agents";
import { invalid, notFound, sameTarget, type Draft, type Refusal, type Target } from "#otp/draft";
import { readLabel } from "#otp/label";
import { isOrchestrator, promote, supervise } from "#otp/roles";

type Args = Commands["agents_adopt"]["args"];

/** The session, its project, its role and its supervision in one step, or nothing. */
export function adopt(draft: Draft, args: Args): Refusal {
  const { agentId, host, projectId, orchestrator = false } = args;
  const known = draft.next.sessions.get(agentId);
  if (known) return known.host === host ? again(draft, known, args) : notFound("session", agentId);
  if (draft.next.hosts.get(host)?.online === false) return { code: "unavailable", reason: `Host ${host} is offline.` };
  const listed = draft.next.found.get(host) ?? [];
  const found = listed.find(({ session }) => session === agentId);
  if (!found) return notFound("session", agentId);
  const project = projectId === undefined ? null : draft.next.projects.get(projectId);
  if (project === undefined) return notFound("project", projectId ?? "");
  const refusal = checkRole(project, orchestrator) ?? checkSupervisor(draft, args);
  if (refusal) return refusal;

  const { name, emoji } = args;
  const session: Session = {
    ...readLabel(found.label), ...(name !== undefined && { name }), ...(emoji !== undefined && { emoji }),
    id: agentId, host, harness: found.harness, workspace: found.workspace ?? `file://${host}/`, createdAt: draft.now,
    // Nobody asked ono for either.
    requested: { model: null, effort: null }, placement: null, resumedFrom: null, adoption: "pending", renamesTaken: 0,
    sequence: 0, ready: false, activeTurn: null, awaitingSubagents: new Map(), blocks: new Map(), ended: null, archived: false,
    assignment: {
      role: "worker", projectId: project?.id ?? null, projectName: project?.name ?? null,
      instructions: project?.instructions ?? "", revision: 0,
    },
  };
  draft.next.sessions = new Map(draft.next.sessions).set(agentId, session);
  // It is not offered again before the next list, also if this fails.
  draft.next.found = new Map(draft.next.found).set(host, listed.filter(other => other !== found));
  draft.next.revision += 1;
  if (project && orchestrator) promote(draft, project.id, agentId);
  else draft.assign(agentId, {});
  command(draft, {
    type: "host_command", request: draft.id("request"), host, session: agentId,
    command: { name: "agents_adopt", args: { agentId } }, label: found.label,
  });
  if (name !== undefined || emoji !== undefined) draft.name(agentId);
  // Registered with the session, so no event can come before its supervisor.
  const target = watcher(args.supervisor, project?.id ?? null);
  // An orchestrator does not supervise itself. If it is replaced, promote adds this.
  if (target && !("orchestratorOf" in target && orchestrator)) {
    supervise(draft, agentId, target, monitor(args.superviseOn, args.superviseOnce, args.superviseDelivery));
  }
  const adopted = draft.next.sessions.get(agentId);
  if (adopted) draft.response = { session: adopted, adopted: true };
  return undefined;
}

/** An adoption fills a vacant role. Taking one over is up to projects_orchestrate. */
function checkRole(project: Project | null, orchestrator: boolean): Refusal {
  if (project?.archived) return { code: "archived" };
  if (!orchestrator) return undefined;
  if (!project) return invalid("projectId", "Name the project that the agent is to orchestrate.");
  return project.orchestrator === "vacant" ? undefined
    : { code: "orchestrator_protected", session: project.orchestrator.session };
}

function checkSupervisor(draft: Draft, { agentId, supervisor }: Args): Refusal {
  if (typeof supervisor !== "string") return undefined;
  if (supervisor === agentId) return invalid("supervisor", "An agent cannot supervise itself.");
  const found = live(draft, supervisor);
  return isRefusal(found) ? found : undefined;
}

/** Who hears of the agent: the supervisor that was named, or else the project's orchestrator. */
function watcher(supervisor: string | null | undefined, project: string | null): Target | null {
  if (typeof supervisor === "string") return { session: supervisor };
  return supervisor === undefined && project !== null ? { orchestratorOf: project } : null;
}

// ─── An agent that ono has already ───────────────────────────────────────────

/** Compared with what is true now, not with the first call. Nothing changes either way. */
function again(draft: Draft, session: Session, args: Args): Refusal {
  if (session.ended) return { code: "session_ended", session: session.id };
  if (!agrees(draft, session, args)) return { code: "already_managed", session };
  draft.response = { session, adopted: false };
  return undefined;
}

function agrees(draft: Draft, session: Session, args: Args): boolean {
  const { name, emoji, projectId, orchestrator = false, supervisor } = args;
  const project = session.assignment.projectId;
  const isAsNamed = (name ?? session.name) === session.name && (emoji ?? session.emoji) === session.emoji;
  if (!isAsNamed || (projectId ?? project) !== project) return false;
  if (orchestrator && !isOrchestrator(draft, session.id)) return false;
  // Without a supervisor the options are those of the role's supervision, as in the first call.
  const target = watcher(supervisor ?? undefined, project);
  const supervision = [...draft.next.supervisions.values()]
    .find(other => other.worker === session.id && target !== null && sameTarget(other.target, target));
  if (typeof supervisor === "string" && !supervision) return false;
  return hasOptions(supervision, args);
}

const SIGNALS = ["completed", "failed", "blocked", "silent"] as const;

function hasOptions(supervision: Supervision | undefined, args: Args): boolean {
  const { superviseOn: on, superviseOnce: once, superviseDelivery: delivery } = args;
  if (on === undefined && once === undefined && delivery === undefined) return true;
  if (!supervision) return false;
  // None at all means every signal, as for a new supervision.
  const asked = on?.length ? on : SIGNALS;
  const heard = supervision.on ?? SIGNALS;
  return (on === undefined || SIGNALS.every(signal => asked.includes(signal) === heard.includes(signal)))
    && (once ?? supervision.once ?? false) === (supervision.once ?? false)
    && (delivery ?? supervision.delivery ?? "followUp") === (supervision.delivery ?? "followUp");
}
