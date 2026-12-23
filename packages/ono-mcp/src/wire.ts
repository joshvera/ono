import type { Harness, Project, Session, Submission } from "ono-otp/contract";

export const HARNESSES = ["claude-code", "codex", "agy", "pi"] as const;
export type WireHarness = (typeof HARNESSES)[number];

export function toHarness(harness: WireHarness): Harness {
  return harness === "claude-code" ? "claude" : harness;
}

export function fromHarness(harness: Harness): WireHarness {
  return harness === "claude" ? "claude-code" : harness;
}

export function address(host: string, id: string): string {
  return `${host}:${id}`;
}

export function parseAddress(raw: string): { host: string; id: string } | null {
  const separator = raw.indexOf(":");
  if (separator <= 0 || separator === raw.length - 1) return null;
  return { host: raw.slice(0, separator), id: raw.slice(separator + 1) };
}

function status(session: Session): string {
  if (session.archived) return "archived";
  if (session.ended) return "unavailable";
  if (session.blocks.size > 0) return "input_required";
  // activeTurn may be stale after a host restart, so an open gate wins.
  if (session.ready) return "idle";
  if (session.activeTurn !== null) return "working";
  // Nothing is running. The gate may still be shut, for example by a composer hold.
  return session.sequence === 0 ? "starting" : "idle";
}

export function wireAgent(session: Session) {
  const id = address(session.host, session.id);
  return {
    id,
    sessionId: id,
    name: session.name,
    ...(session.emoji === "" ? {} : { emoji: session.emoji }),
    harness: fromHarness(session.harness),
    status: status(session),
    workspace: wireWorkspace(session),
  };
}

function wireWorkspace({ host, workspace }: Session): string {
  if (/^file:\/\//i.test(workspace)) return workspace;
  return `file://${host}${workspace.startsWith("/") ? "" : "/"}${workspace}`;
}

export function wireRef(session: Session) {
  return { id: address(session.host, session.id), host: session.host, hostId: session.host, sessionId: session.id };
}

// members must include the coordinator, which always belongs to its project.
export function wireProject(project: Project, members: readonly Session[]) {
  const { coordinator } = project;
  const holder = coordinator === "vacant" ? undefined : members.find(({ id }) => id === coordinator.session);
  return {
    id: project.id,
    name: project.name,
    icon: project.icon,
    instructions: project.instructions,
    pinned: project.pinned,
    archived: project.archived,
    // The role can be lost between the two reads. A coordinator that is gone is a vacancy.
    coordinator: holder ? wireRef(holder) : "vacant",
    sessions: members.map(wireRef),
  };
}

export function wireSubmission(
  host: string, agentId: string, submission: Submission, sent: { requestId?: string; delivery?: string } = {},
) {
  return { id: address(host, submission.id), agentId, ...sent, ...submissionState(submission) };
}

function submissionState(submission: Submission) {
  switch (submission.status) {
    case "queued":
    case "cancelled":
      return { state: submission.status };
    case "delivered":
      return { state: "running" };
    case "busy":
      return { state: "failed", error: { code: "busy", message: `The agent could not take a turn (${submission.state}).` } };
    // Not terminal, and not safe to resend: the text may already be in the tab.
    case "unconfirmed":
      return {
        state: "running",
        error: { code: "unconfirmed", message: "Delivery could not be confirmed. A person has to decide in the viewer; do not resend." },
      };
  }
}
