import type { Commands, Project, State } from "./contract";
import { invalid, notFound, sameTarget, type Draft, type Refusal } from "#otp/draft";
import { releaseMisdirected } from "#otp/mailbox";
import { isCoordinator, promote, superviseByRole, unsupervise, vacate } from "#otp/roles";

type Args<K extends keyof Commands> = Commands[K]["args"];

// Claude Code takes at most 10,000 characters of hook context. The rest is for the framing.
export const ASSIGNMENT_LIMIT = 9_000;

const nameKey = (name: string) => name.normalize("NFC").toLowerCase();

function checkRevision(draft: Draft, revision: number | undefined): Refusal {
  const current = draft.next.revision;
  return revision === undefined || revision === current ? undefined : { code: "revision_conflict", current };
}

function checkText(state: State, project: Pick<Project, "id" | "name" | "instructions">): Refusal {
  if (!project.name.trim()) return invalid("name", "A project needs a name.");
  const taken = [...state.projects.values()]
    .some(other => other.id !== project.id && nameKey(other.name) === nameKey(project.name));
  if (taken) return invalid("name", "A project with this name already exists.");
  // onod sends both as JSON, so count what escaping adds.
  const { name, instructions } = project;
  return JSON.stringify({ name, instructions }).length > ASSIGNMENT_LIMIT
    ? invalid("instructions", `The name and instructions must fit in ${ASSIGNMENT_LIMIT} characters.`) : undefined;
}

export function create(draft: Draft, args: Args<"projects_create">): Refusal {
  const { revision, sessions = [], ...fields } = args;
  const project: Project = {
    id: draft.id("project"), instructions: "", placement: null, harness: null, archived: false,
    pinned: false, icon: "", coordinator: "vacant", vacancyReason: null, ...fields,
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
  if (project.name === old.name && project.instructions === old.instructions) return undefined;
  for (const session of draft.next.sessions.values()) {
    if (session.assignment.projectId !== projectId) continue;
    draft.assign(session.id, { projectName: project.name, instructions: project.instructions });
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
  if (project?.archived) return invalid("projectId", "Restore this project before adding sessions.");
  for (const id of sessions) {
    const session = draft.next.sessions.get(id);
    if (!session) return notFound("session", id);
    const old = session.assignment.projectId;
    if (old === projectId) continue;
    const vacates = old !== null && isCoordinator(draft, id);
    draft.assign(id, {
      role: "worker", projectId, projectName: project?.name ?? null, instructions: project?.instructions ?? "",
    });
    const watchers = [...draft.next.supervisions.values()].filter(({ worker }) => worker === id);
    if (old !== null) {
      const role = { coordinatorOf: old };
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

export function coordinate(draft: Draft, args: Args<"projects_coordinate">): Refusal {
  const refusal = checkRevision(draft, args.revision);
  if (refusal) return refusal;
  const { projectId, session: id, mode } = args;
  const project = draft.next.projects.get(projectId);
  if (!project) return notFound("project", projectId);
  if (project.archived) return invalid("projectId", "Restore this project first.");
  const session = draft.next.sessions.get(id);
  if (!session) return notFound("session", id);
  // A session being deleted is archived ahead of its end.
  if (session.ended || session.archived) return { code: "session_ended", session: id };
  const holder = project.coordinator === "vacant" ? null : project.coordinator.session;
  if (holder === id) return undefined;
  if (mode === "coordinate" && holder !== null) return { code: "coordinator_protected", session: holder };
  const member = session.assignment.projectId;
  if (member !== projectId) {
    if (member !== null) return invalid("session", "The session belongs to another project.");
    if (mode === "promote") return invalid("session", "Only a member of this project can be promoted.");
    const refused = refile(draft, [id], projectId);
    if (refused) return refused;
  } else draft.next.revision += 1;
  promote(draft, projectId, id);
  return undefined;
}
