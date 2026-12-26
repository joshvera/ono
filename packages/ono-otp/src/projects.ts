import type { Commands, Project, State } from "./contract";
import { ASSIGNMENT_LIMIT, assignmentFor, fits, instructionsFor } from "#otp/assignment";
import { invalid, nameKey, notFound, sameTarget, type Draft, type Refusal } from "#otp/draft";
import { releaseMisdirected } from "#otp/mailbox";
import { isOrchestrator, promote, superviseByRole, unsupervise, vacate } from "#otp/roles";
import * as timers from "#otp/timers";

type Args<K extends keyof Commands> = Commands[K]["args"];

function checkRevision(draft: Draft, revision: number | undefined): Refusal {
  const current = draft.next.revision;
  return revision === undefined || revision === current ? undefined : { code: "revision_conflict", current };
}

function checkText(state: State, project: Project): Refusal {
  if (!project.name.trim()) return invalid("name", "A project needs a name.");
  const taken = [...state.projects.values()]
    .some(other => other.id !== project.id && nameKey(other.name) === nameKey(project.name));
  if (taken) return { code: "already_exists" };
  const { name, instructions } = project;
  if (!fits(name, instructions)) {
    return invalid("instructions", `The name and instructions must fit in ${ASSIGNMENT_LIMIT} characters.`);
  }
  // Any member can get the role, so both have to fit now and not at the handover.
  for (const role of ["orchestrator", "worker"] as const) {
    if (fits(name, instructionsFor(project, role))) continue;
    return invalid(`${role}Instructions`,
      `The name, the shared instructions and those for the ${role} must fit in ${ASSIGNMENT_LIMIT} characters together.`);
  }
  return undefined;
}

export function create(draft: Draft, args: Args<"projects_create">): Refusal {
  const { revision, sessions = [], ...fields } = args;
  const project: Project = {
    id: draft.id("project"), instructions: "", placement: null, harness: null, archived: false,
    pinned: false, icon: "", orchestrator: "vacant", vacancyReason: null, ...fields,
  };
  const refusal = checkRevision(draft, revision) ?? checkText(draft.next, project);
  if (refusal) return refusal;
  draft.next.projects = new Map(draft.next.projects).set(project.id, project);
  return refile(draft, sessions, project.id);
}

export function update(draft: Draft, args: Args<"projects_update">): Refusal {
  const { revision, projectId, ...fields } = args;
  const old = draft.next.projects.get(projectId);
  if (!old) return notFound("project", projectId);
  const project = { ...old, ...fields };
  const refusal = checkRevision(draft, revision) ?? checkText(draft.next, project);
  if (refusal) return refusal;
  draft.project(projectId, project);
  draft.next.revision += 1;
  if (project.archived) timers.archive(draft, projectId);
  for (const { id, assignment } of draft.next.sessions.values()) {
    if (assignment.projectId !== projectId) continue;
    const next = assignmentFor(project, assignment.role);
    // A text for the other role does not concern it, and it is not to read its own again.
    if (next.projectName === assignment.projectName && next.instructions === assignment.instructions) continue;
    draft.assign(id, next);
  }
  return undefined;
}

export function move(draft: Draft, args: Args<"projects_move">): Refusal {
  return checkRevision(draft, args.revision) ?? refile(draft, args.sessions, args.projectId);
}

/** Changes who the sessions work for. Their tabs stay where they are. */
function refile(draft: Draft, sessions: readonly string[], projectId: string | null): Refusal {
  const project = projectId === null ? null : draft.next.projects.get(projectId);
  if (project === undefined) return notFound("project", projectId ?? "");
  if (project?.archived) return { code: "archived" };
  for (const id of sessions) {
    const session = draft.next.sessions.get(id);
    if (!session) return notFound("session", id);
    const old = session.assignment.projectId;
    if (old === projectId) continue;
    const vacates = old !== null && isOrchestrator(draft, id);
    draft.assign(id, assignmentFor(project, "worker"));
    const watchers = [...draft.next.supervisions.values()].filter(({ worker }) => worker === id);
    if (old !== null) {
      const role = { orchestratorOf: old };
      unsupervise(draft, ({ worker, target }) => worker === id && sameTarget(target, role));
      if (vacates) vacate(draft, old, "moved");
    }
    const explicit = watchers.length > 0 && watchers.every(({ target }) => "session" in target);
    if (projectId !== null && !session.ended && !explicit) superviseByRole(draft, id, projectId);
  }
  releaseMisdirected(draft);
  draft.next.revision += 1;
  return undefined;
}

export function orchestrate(draft: Draft, args: Args<"projects_orchestrate">): Refusal {
  const refusal = checkRevision(draft, args.revision);
  if (refusal) return refusal;
  const { projectId, session: id, mode } = args;
  const project = draft.next.projects.get(projectId);
  if (!project) return notFound("project", projectId);
  if (project.archived) return { code: "archived" };
  const session = draft.next.sessions.get(id);
  if (!session) return notFound("session", id);
  // A session being deleted is archived ahead of its end.
  if (session.ended || session.archived) return { code: "session_ended", session: id };
  const holder = project.orchestrator === "vacant" ? null : project.orchestrator.session;
  if (holder === id) return undefined;
  if (mode === "assign" && holder !== null) return { code: "orchestrator_protected", session: holder };
  const member = session.assignment.projectId;
  if (member !== projectId) {
    if (mode === "promote") return { code: "not_a_member" };
    if (member !== null) return { code: "session_in_other_project" };
    const refused = refile(draft, [id], projectId);
    if (refused) return refused;
  } else draft.next.revision += 1;
  promote(draft, projectId, id);
  return undefined;
}
