import type { About, Lifecycle, Outcome, Run, Session, Signal, SignalKind, StuckCause } from "./contract";

export const inline = (text: string) => text.replace(/\s+/g, " ").trim();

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

const FAILED: Record<Exclude<Outcome, "completed">, { one: string; many: string }> = {
  errored: { one: "failed with an error", many: "failed with an error" },
  interrupted: { one: "was interrupted", many: "were interrupted" },
  unknown: { one: "ended, outcome not seen", many: "ended, outcome not seen" },
};

/** onod names a turn by its session and a number. The first line of a wake has the session already. */
export const turnName = (id: string, worker: string) =>
  `turn ${id.startsWith(`${worker}:`) ? id.slice(worker.length + 1) : id}`;

/** What one signal says about all the failures that it stands for. */
export const repeated = ({ repeats, outcome, turns: [first, last] }: Run) =>
  `${repeats} turns ${FAILED[outcome].many}, from ${first} to ${last}`;

const listed = (notes: readonly string[]) => notes.length ? ` (${notes.join("; ")})` : "";

/**
 * What a supervisor hears about one of the worker's events, or null if it hears nothing.
 * request is the prompt that the turn took, if that is known.
 */
export function describe(
  event: Lifecycle, worker: string, request?: string,
): { kind: Signal; detail: string } | null {
  const turn = (id: string) => turnName(id, worker);
  const forIt = request === undefined ? "" : ` for ${request}`;
  switch (event.type) {
    case "resting":
      return { kind: "completed", detail: `${turn(event.turn)} stopped${forIt} (background jobs still running)` };
    case "blocked":
      return { kind: "blocked", detail: `waiting for a person${forIt}: ${inline(event.on)}` };
    case "turn_ended": {
      if (event.outcome !== "completed") {
        return { kind: "failed", detail: `${turn(event.turn)} ${FAILED[event.outcome].one}${forIt}` };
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

/** It says what is known: how long nothing was heard, and not why. */
export const silent = (turn: string, worker: string, minutes: number, request?: string) =>
  `nothing heard for ${minutes} minutes in ${turnName(turn, worker)}${request === undefined ? "" : ` for ${request}`} (a long job or a hang)`;

const STUCK: Record<StuckCause, string> = {
  unconfirmed: "nobody knows whether the agent got it, and a person has to decide. Do not send it again",
  offline: "its host is offline",
  composer: "a person has to look at the tab, which takes no prompt",
};

export const stuck = (cause: StuckCause, requestId: string, minutes: number) =>
  `prompt ${clip(inline(requestId), 60)} has been stuck for ${minutes} minutes: ${STUCK[cause]}`;

export const aboutOf = ({ host, emoji, name }: Session): About => ({ host, label: inline(`${emoji} ${name}`) });

/** With the agentId that the agents_* tools take. */
export function address({ host, label }: About, worker: string): string {
  const agentId = `${host}:${worker}`;
  return label ? `${clip(label, 60)} (${agentId})` : agentId;
}

export function clip(text: string, limit: number): string {
  const characters = [...text];
  return characters.length > limit ? `${characters.slice(0, limit - 1).join("")}…` : text;
}

/** A signal by itself, as it waits and as a person can read it. */
export const format = (kind: SignalKind, about: About, worker: string, detail: string) =>
  `[Supervision: ${kind}] ${address(about, worker)}\n${detail}`;
