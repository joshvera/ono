import type { Lifecycle, Session } from "./contract";
import type { Signal } from "./draft";

const inline = (text: string) => text.replace(/\s+/g, " ").trim();

const REASONS = {
  normal: "the session was closed",
  crashed: "the session crashed",
  host_rebooted: "the machine rebooted",
};

type Ended = Extract<Lifecycle, { type: "ended" }>;

function evidence(event: Ended): string {
  if (!event.evidence) return "";
  return "exit_code" in event.evidence
    ? ` (exit code ${event.evidence.exit_code})`
    : ` (signal ${inline(event.evidence.signal)})`;
}

/** What a supervisor hears about an event, or null if it hears nothing. */
export function describe(event: Lifecycle): { kind: Signal; detail: string } | null {
  switch (event.type) {
    case "resting":
      return { kind: "completed", detail: `Turn ${event.turn} stopped but its background jobs still run.` };
    case "blocked":
      return { kind: "blocked", detail: `Waiting for a person: ${inline(event.on)}.` };
    case "turn_ended": {
      if (event.outcome !== "completed") {
        const detail = {
          errored: `Reason: turn ${event.turn} ended with an error.`,
          interrupted: `Reason: turn ${event.turn} was interrupted.`,
          unknown: `Reason: the outcome of turn ${event.turn} was not seen. Read the session.`,
        }[event.outcome];
        return { kind: "failed", detail };
      }
      const notes = [`Turn ${event.turn} completed.`];
      if (event.subagents === "unknown") notes.push("It is unknown whether its subagents still run.");
      else if (event.subagents > 0) notes.push(`${event.subagents} of its subagents still running.`);
      if (event.asked) notes.push("It called the question tool, so it may be waiting for an answer.");
      return { kind: "completed", detail: notes.join(" ") };
    }
    case "subagents_ended":
      return event.outcome === "finished"
        ? { kind: "completed", detail: `The counted subagents of turn ${event.turn} have finished.` }
        : { kind: "failed", detail: `Reason: onod lost track of the subagents of turn ${event.turn}.` };
    case "ended": {
      if (!event.stranded && event.reason !== "crashed") return null;
      const cut = event.stranded ? ", possibly during a turn" : "";
      return { kind: "failed", detail: `Reason: ${REASONS[event.reason]}${evidence(event)}${cut}.` };
    }
    case "ready":
    case "working":
    case "gap":
    case "unblocked":
      return null;
  }
}

export function format(kind: Signal, worker: Session, detail: string, supervision: string): string {
  // As the tools want it.
  const agentId = `${worker.host}:${worker.id}`;
  const label = inline(`${worker.emoji} ${worker.name}`) || worker.id;
  return [
    `[Supervision: ${kind}] ${label} (${agentId}), supervision ${supervision}`,
    detail,
    `Use agents_get(agentId: "${agentId}") or agents_history(agentId: "${agentId}") to inspect.`,
  ].join("\n");
}
