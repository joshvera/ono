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

/** Without a text for the role, the shared one as it is. */
export function instructionsFor(project: Texts, role: Role): string {
  const { instructions: shared, orchestratorInstructions, workerInstructions } = project;
  const own = (role === "orchestrator" ? orchestratorInstructions : workerInstructions) ?? "";
  if (!own.trim()) return shared;
  return `${shared.trim() ? `${shared}\n\n` : ""}${HEADING[role]}\n${own}`;
}

export function assignmentFor(project: Project | null, role: Role): Omit<Assignment, "revision"> {
  return project
    ? { role, projectId: project.id, projectName: project.name, instructions: instructionsFor(project, role) }
    : { role, projectId: null, projectName: null, instructions: "" };
}

/** onod sends both as JSON, so count what escaping adds. */
export const fits = (name: string, instructions: string): boolean =>
  JSON.stringify({ name, instructions }).length <= ASSIGNMENT_LIMIT;
