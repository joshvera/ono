// Compile against the public workspace export, including command-specific results.
import { withDigest } from "ono-otp/request";
import type { CancelResult, ContractError, Effect, Input, Otp, Placement, Session, State, Submission } from "ono-otp/contract";

export async function create(otp: Otp, placement: Placement): Promise<Session | null> {
  const project = await otp.query("projects_get", { name: "Ono" });
  if (!project.ok || project.value.project.orchestrator === "vacant") return null;
  const agent = await otp.command("agents_create", await withDigest({
    projectId: project.value.project.id, idempotencyKey: "first", placement, prompt: "Review",
  }));
  return agent.ok ? agent.value.session : null;
}

// @ts-expect-error A split and a group are mutually exclusive.
export const ambiguous: Placement = { group: "one", splitWith: "s" };
// @ts-expect-error A delayed clear must identify its target.
export const stale: Input = { type: "clear", clear: { session: "s" } };

export const wake: Effect = {
  type: "host_command", request: "r", host: "h", session: "new",
  command: { name: "agents_wake", args: { agentId: "old" } },
  harness: "codex", workspace: "file://h/work", placement: { group: "work" }, resumedFrom: "old",
};
export const refused: Input = {
  type: "host_result", request: wake.request, session: wake.session,
  result: { type: "failed", reason: "Rex refused the open" },
};

export function offerClear(hold: State["uncleared"][number]): Input {
  return { type: "clear", clear: hold.key };
}

export const stuck: Input = {
  type: "tab_hold", key: { session: "new", attempt: "a" }, state: "submitted",
};

// @ts-expect-error The prior session cannot substitute for the allocated session.
export const missingSession: Effect = { ...wake, session: undefined };
// @ts-expect-error An acknowledgement without the gate cannot resume delivery.
export const missingGate: Input = { type: "cleared", key: stuck.key };

export const stop: Effect = { type: "stop", stop: { session: "s", turn: "working-1" } };
export const blocked: Input = { type: "stop_result", stop: stop.stop, result: "blocked" };
export const held: Input = { type: "tab_hold", key: { session: "s", hold: "ended-1" }, state: "held" };
export const clearHold: Effect = { type: "clear", clear: held.key };
// @ts-expect-error An attempt cannot identify a turn to stop.
export const stopAttempt: Effect = { type: "stop", stop: stuck.key };
// @ts-expect-error An attempt and a turn cannot be mixed in one clear.
export const mixed: Input = { type: "clear", clear: { session: "s", attempt: "a", turn: "t" } };

export const clearBoth: Effect = { type: "clear", clear: { ...held.key, attempt: "a" } };
export const uncertain: Input = { type: "stop_result", stop: stop.stop, result: "uncertain" };
export const lost: Input = { type: "stop_result", stop: stop.stop, result: "lost" };
// @ts-expect-error A working ID cannot clear a composer hold.
export const clearWorking: Effect = { type: "clear", clear: stop.stop };
// @ts-expect-error A hold ID cannot stop a turn.
export const stopHold: Effect = { type: "stop", stop: held.key };
// @ts-expect-error The old reply did not distinguish an unconfirmed key.
export const requested: Input = { type: "stop_result", stop: stop.stop, result: "requested" };

const immediate = {
  message: "m", target: { session: "s" }, text: "now", createdAt: 1,
  source: { type: "prompt", agentId: "s", digest: "d", requestId: "r" }, delivery: "turn",
} satisfies State["inFlight"][number]["mail"];
// @ts-expect-error A turn may be in flight but cannot wait for ready.
export const queuedTurn: State["mailbox"][number] = immediate;
export const priority: State["mailbox"][number] = { ...immediate, delivery: "interrupt" };

export const busy: ContractError = { code: "busy", state: "held" };
const meta = { id: "r", requestId: "r", agentId: "s", createdAt: 1, updatedAt: 1 };
export const refusedTurn: Submission = { ...meta, delivery: "turn", status: "busy", state: busy.state };
export const linked: Input = {
  type: "turn_linked", key: { ...stuck.key, message: "m" }, turn: "working-1",
};
// @ts-expect-error An unconfirmed paste requires an attempt key and a decision.
export const refusedPaste: Submission = { ...meta, delivery: "turn", status: "busy", state: "unconfirmed" };

export const notLinked: CancelResult = { status: "not_linked" };
export const closing: Input = {
  type: "reply", key: linked.key, result: { type: "busy", state: "closing" },
};
export const noHolds: Input = { type: "tab_holds", host: "h", holds: [] };
// @ts-expect-error A delta releasing a hold cannot appear in an active snapshot.
export const releaseInSnapshot: Input = { ...noHolds, holds: [{ state: "freed", key: held.key }] };
