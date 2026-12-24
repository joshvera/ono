import type { Lifecycle, Session } from "./contract";
import type { Signal } from "./draft";

const inline = (text: string) => text.replace(/\s+/g, " ").trim();

const REASONS = {
  normal: "session closed",
  crashed: "session crashed",
  host_rebooted: "machine rebooted",
};

type Ended = Extract<Lifecycle, { type: "ended" }>;

function evidence(event: Ended): string {
  if (!event.evidence) return "";
  return "exit_code" in event.evidence
    ? ` (exit code ${event.evidence.exit_code})`
    : ` (signal ${inline(event.evidence.signal)})`;
}

const listed = (notes: readonly string[]) => notes.length ? ` (${notes.join("; ")})` : "";

/**
 * What a supervisor hears about one of the worker's events, or null if it hears nothing.
 * request is the prompt that the turn took, if that is known.
 */
export function describe(
  event: Lifecycle, worker: string, request?: string,
): { kind: Signal; detail: string } | null {
  // onod names a turn by its session and a number. The first line has the session already.
  const turn = (id: string) => `turn ${id.startsWith(`${worker}:`) ? id.slice(worker.length + 1) : id}`;
  const forIt = request === undefined ? "" : ` for ${request}`;
  switch (event.type) {
    case "resting":
      return { kind: "completed", detail: `${turn(event.turn)} stopped${forIt} (background jobs still running)` };
    case "blocked":
      return { kind: "blocked", detail: `waiting for a person${forIt}: ${inline(event.on)}` };
    case "turn_ended": {
      if (event.outcome !== "completed") {
        const how = {
          errored: "failed with an error",
          interrupted: "was interrupted",
          unknown: "ended, outcome not seen",
        }[event.outcome];
        return { kind: "failed", detail: `${turn(event.turn)} ${how}${forIt}` };
      }
      const notes: string[] = [];
      if (event.subagents === "unknown") notes.push("subagents: unknown");
      else if (event.subagents > 0) notes.push(`subagents: ${event.subagents} running`);
      if (event.asked) notes.push("asked a question");
      return { kind: "completed", detail: `${turn(event.turn)} completed${forIt}${listed(notes)}` };
    }
    case "subagents_ended":
      return event.outcome === "finished"
        ? { kind: "completed", detail: `${turn(event.turn)}${forIt}: counted subagents finished` }
        : { kind: "failed", detail: `${turn(event.turn)}${forIt}: lost track of its subagents` };
    case "ended": {
      if (!event.stranded && event.reason !== "crashed") return null;
      const cut = event.stranded ? `, possibly during a turn${forIt}` : "";
      return { kind: "failed", detail: `${REASONS[event.reason]}${evidence(event)}${cut}` };
    }
    case "ready":
    case "working":
    case "gap":
    case "unblocked":
      return null;
  }
}

/** The whole wake. Its first line has the agentId that the agents_* tools take, and each other line one signal. */
export function format(kind: Signal, worker: Session, detail: string): string {
  const label = inline(`${worker.emoji} ${worker.name}`);
  const agentId = `${worker.host}:${worker.id}`;
  return `[Supervision: ${kind}] ${label ? `${label} (${agentId})` : agentId}\n${detail}`;
}
