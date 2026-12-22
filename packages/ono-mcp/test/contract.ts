// Compile against the public workspace export, including command-specific results.
import type { Otp, Input, Placement, Session } from "ono-otp/contract";

export async function create(otp: Otp, placement: Placement): Promise<Session | null> {
  const project = await otp.query("projects_get", { name: "Ono" });
  if (!project.ok || project.value.coordinator === "vacant") return null;
  const agent = await otp.command("agents_create", {
    projectId: project.value.id, idempotencyKey: "first", placement, prompt: "Review",
  });
  return agent.ok ? agent.value : null;
}

// @ts-expect-error A split and a group are mutually exclusive.
export const ambiguous: Placement = { group: "one", splitWith: "s" };
// @ts-expect-error A delayed clear must identify its attempt.
export const stale: Input = { type: "clear", clear: { session: "s" } };
