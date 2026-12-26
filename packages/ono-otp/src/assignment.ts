// What a session is told of its project (RFD 0001, "Project context"): the instructions for everybody, then those for its own role.
// Put together here, so onod gets one text and need not know that there are three.
import type { Assignment, Project, Role } from "./contract";

// Claude Code takes at most 10,000 characters of hook context. The rest is for the framing
// and the orchestrator's contract, which onod adds.
export const ASSIGNMENT_LIMIT = 8_000;

const HEADING = {
  orchestrator: "For this project's orchestrator only:",
  worker: "For this project's workers only:",
} as const satisfies Record<Role, string>;

type Texts = Pick<Project, "name" | "instructions" | "orchestratorInstructions" | "workerInstructions">;

const ownOf = ({ orchestratorInstructions, workerInstructions }: Texts, role: Role) =>
  (role === "orchestrator" ? orchestratorInstructions : workerInstructions) ?? "";

const join = (shared: string, role: Role, own: string) => `${shared && `${shared}\n\n`}${HEADING[role]}\n${own}`;

/** Without a text for the role, the shared one as it is. */
export function instructionsFor(project: Texts, role: Role): string {
  const { instructions: shared } = project;
  const own = ownOf(project, role);
  return own.trim() ? join(shared.trim() && shared, role, own) : shared;
}

export function assignmentFor(project: Project | null, role: Role): Omit<Assignment, "revision"> {
  return project
    ? { role, projectId: project.id, projectName: project.name, instructions: instructionsFor(project, role) }
    : { role, projectId: null, projectName: null, instructions: "" };
}

/** onod sends both as JSON, so count what escaping adds. */
const fits = (name: string, instructions: string) => JSON.stringify({ name, instructions }).length <= ASSIGNMENT_LIMIT;

/** Blank texts count too. Nobody is told of them, but they are stored. */
export function fitsFor(project: Texts, role: Role): boolean {
  const { name, instructions: shared } = project;
  const own = ownOf(project, role);
  return fits(name, own ? join(shared, role, own) : shared);
}

export const fitsShared = ({ name, instructions }: Texts): boolean => fits(name, instructions);
