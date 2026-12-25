// What onod and ono-worker say to each other on the host connection, one JSON object per text message.
// Everything but the elicitation messages, `adopt` with its answer, and `refused` is ono-otp's own Input and Effect.
import type {
  ActiveHold, AttemptKey, AttemptState, BusyState, Clear, Commands, ContractError, DeliveryResult, Effect, Event, FailureCause,
  FoundAgent, Harness, HoldKey, HostFeature, HostReport, HostResult, Input, Lifecycle, RestartAnswer, StopResult, Unresolved, Written,
} from "ono-otp/contract";
import { count, flag, integer, isRecord, json, list, Malformed, nullable, object, oneOf, optional, record, text } from "#worker/parse";
import type { Parse } from "#worker/parse";
import type { UnresolvedView } from "#worker/view";

export type Answer = Commands["elicitation_create"]["value"];

/** `ono adopt`. It names no project and no role, because an agent can run `ono` too. null is not given. */
export type Adopt = { type: "adopt"; request: string; session: string; name: string | null; emoji: string | null };

/** A person's answer for a message that nobody could confirm. */
export type Decision = Extract<Input, { type: "settle" }>["settle"];

/** From onod. */
export type HostMessage =
  | HostReport
  | { type: "event"; event: Event }
  | { type: "reply"; key: Unresolved; result: DeliveryResult }
  | { type: "unresolved"; key: Unresolved }
  | Adopt
  // `ono settle`. onod passes a decision on only if an administrator has approved exactly this one (RFD 0001, section 6).
  | { type: "ask_unresolved"; request: string; session: string }
  | { type: "decide"; request: string; decision: Decision }
  // `ono restart` (RFD 0010), which onod does only with an administrator's approval. Without apply it
  // only asks whether the session can be restarted. With it, the session has ended.
  | { type: "restart"; request: string; session: string; apply: boolean }
  | { type: "elicit_result"; request: string; answer: Answer };

/** To onod. */
export type WorkerMessage =
  | Exclude<Effect, { type: "alarm" | "elicit" }>
  | Extract<Effect, { type: "elicit" }> & { request: string }
  // Answered elsewhere or timed out. The question can be taken down.
  | { type: "elicit_closed"; request: string }
  // null: the agent is registered, and the host command agents_adopt goes out unless it was before.
  | { type: "adopt_result"; request: string; error: string | null }
  // null: this host has no such session.
  | { type: "unresolved_list"; request: string; prompts: readonly UnresolvedView[] | null }
  | { type: "decide_result"; request: string; error: string | null }
  | { type: "restart_result"; request: string } & RestartAnswer
  // This event was not stored. After sequence_gap, send again from `expected`. After not_found the
  // session does not exist here, and no repeat will change that.
  | { type: "refused"; session: string; id: string; error: ContractError };

/** Why ono-worker closed a host connection, for control or for transcripts (history.ts). */
export const CLOSE = {
  /** onod said something ono-worker does not understand. The reason says what. */
  malformed: 4400,
  /** onod spoke for a session of another host. */
  forbidden: 4403,
  /** No ping for SILENCE_MS. */
  silent: 4408,
  /** The same host connected again. Do not reconnect from here. */
  replaced: 4409,
} as const;

/** onod sends the text "ping" at least every PING_MS and gets "pong". It costs the worker nothing. */
export const PING_MS = 30_000;
export const SILENCE_MS = 90_000;

/** The header of the handshake in which onod lists what it knows, by comma. Without it, nothing. */
export const FEATURES_HEADER = "ono-features";
const FEATURES: readonly HostFeature[] = ["effort", "names", "recovery", "adopt"];

/** Names from a newer onod are ignored. */
export function featuresOf(header: string | null): readonly HostFeature[] {
  const named = (header ?? "").split(",").map(name => name.trim());
  return FEATURES.filter(feature => named.includes(feature));
}

// ─── Parsing ─────────────────────────────────────────────────────────────────

const unresolved = object<Unresolved>({ message: text, session: text, attempt: text });
const attemptKey = object<AttemptKey>({ session: text, attempt: text });
const holdKey = object<HoldKey>({ session: text, hold: text });
const attemptState = optional(oneOf<AttemptState>("submitted", "dirty"));

export const clear: Parse<Clear> = (value, at) => {
  const from = record(value, at);
  if (from.attempt === undefined) return holdKey(value, at);
  const state = attemptState(from.state, `${at}.state`);
  return {
    ...attemptKey(value, at), ...(state === undefined ? {} : { state }),
    ...(from.hold === undefined ? {} : { hold: text(from.hold, `${at}.hold`) }),
  };
};

export const decision: Parse<Decision> = (value, at) => {
  const { seen, ...decided } = object({
    message: text, session: text, attempt: text, action: oneOf("read", "resend", "release"), seen: optional(count),
  })(value, at);
  return seen === undefined ? decided : { ...decided, seen };
};

const activeHold: Parse<ActiveHold> = (value, at) => {
  const { state, key } = record(value, at);
  switch (oneOf("dirty", "submitted", "held")(state, `${at}.state`)) {
    case "dirty": return { state: "dirty", key: attemptKey(key, `${at}.key`) };
    case "submitted": return { state: "submitted", key: attemptKey(key, `${at}.key`) };
    case "held": return { state: "held", key: holdKey(key, `${at}.key`) };
  }
};

const busyState = oneOf<BusyState>(
  "rex_unavailable", "closing", "starting", "working", "blocked", "typing", "submitted", "dirty", "held", "composer",
  "unconfirmed");

const deliveryResult: Parse<DeliveryResult> = (value, at) => {
  const { type, state } = record(value, at);
  const kind = oneOf("delivered", "busy", "session_ended")(type, `${at}.type`);
  return kind === "busy" ? { type: kind, state: busyState(state, `${at}.state`) } : { type: kind };
};

const stopResult = oneOf<StopResult>("sent", "uncertain", "already_over", "lost", "blocked", "unavailable");

const hostResult: Parse<HostResult> = (value, at) => {
  const { type, reason } = record(value, at);
  const kind = oneOf("ok", "failed")(type, `${at}.type`);
  return kind === "ok" ? { type: kind } : { type: kind, reason: text(reason, `${at}.reason`) };
};

/** Up to the last minute of the year 9999. ono-otp rounds up to the minute, and writes four digits for the year. */
const isTime = (value: unknown): value is number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value <= 253_402_300_740;

/**
 * A newer onod can know more kinds. Malformed would close the connection of the whole host, so a kind that is not known
 * is "other", and a time that is none is left out.
 */
const failureCause: Parse<FailureCause> = value => {
  if (!isRecord(value)) return { type: "other" };
  const { type, resets_at } = value;
  switch (type) {
    case "usage_limit": return { type, ...(isTime(resets_at) && { resets_at }) };
    case "auth":
    case "overloaded":
    case "connection": return { type };
    default: return { type: "other" };
  }
};

const lifecycle: Parse<Lifecycle> = (value, at) => {
  const from = record(value, at);
  const type = oneOf("ready", "working", "resting", "continued", "blocked", "unblocked", "turn_ended", "failure_explained", "subagents_ended",
    "gap", "ended")(from.type, `${at}.type`);
  switch (type) {
    case "ready":
    case "gap":
    case "working": return { type };
    case "blocked": return { type, ...object({ on: text, record: nullable(text) })(value, at) };
    case "unblocked": return { type, ...object({ record: nullable(text) })(value, at) };
    case "continued":
    case "resting": return { type, ...object({ turn: text })(value, at) };
    case "turn_ended": return { type, ...object({
      turn: text,
      outcome: oneOf("completed", "errored", "interrupted", "unknown"),
      subagents: (left: unknown, where: string) => left === "unknown" ? left : count(left, where),
      asked: flag,
    })(value, at), ...(from.cause !== undefined && { cause: failureCause(from.cause, `${at}.cause`) }) };
    case "failure_explained": return { type, ...object({ turn: text, cause: failureCause })(value, at) };
    case "subagents_ended": return { type, ...object({ turn: text, outcome: oneOf("finished", "unknown") })(value, at) };
    case "ended": return { type, ...object({
      reason: oneOf("normal", "crashed", "host_rebooted"), stranded: flag, evidence: nullable(evidence),
    })(value, at) };
  }
};

const evidence: Parse<{ exit_code: number } | { signal: string }> = (value, at) =>
  isRecord(value) && "signal" in value ? object({ signal: text })(value, at) : object({ exit_code: integer })(value, at);

const foundAgent = object<FoundAgent>({
  session: text, harness: oneOf<Harness>("claude", "codex", "agy", "pi"), workspace: nullable(text), label: nullable(text),
});

const written = object<Written>({ session: text, quietSeconds: count });

const event = object<Event>({ id: text, session: text, sequence: count, event: lifecycle });

export const answer: Parse<Answer> = (value, at) => {
  const { action, content } = record(value, at);
  return {
    action: oneOf("accept", "decline", "cancel")(action, `${at}.action`),
    ...(content === undefined ? {} : { content: record(content, `${at}.content`) }),
  };
};

export function parseHostMessage(source: string): HostMessage {
  const value = json(source);
  const from = record(value, "message");
  const at = "message";
  switch (from.type) {
    case "event": return { type: from.type, event: event(from.event, "event") };
    case "reply": return { type: from.type, ...object({ key: unresolved, result: deliveryResult })(value, at) };
    case "unresolved": return { type: from.type, key: unresolved(from.key, "key") };
    case "settled":
    case "confirmed": return { type: from.type, ...object({ key: unresolved, gateOpen: flag })(value, at) };
    case "cleared": return { type: from.type, ...object({ key: clear, gateOpen: flag })(value, at) };
    case "clear_failed": return { type: from.type, key: clear(from.key, "key") };
    case "taken": return { type: from.type, key: unresolved(from.key, "key") };
    case "composer_refusal": return { type: from.type, ...object({ session: text, refused: flag })(value, at) };
    case "composer_refusals": return { type: from.type, ...object({ host: text, sessions: list(text) })(value, at) };
    case "received": return { type: from.type, ...object({ session: text, record: text })(value, at) };
    case "turn_linked": return { type: from.type, ...object({ key: unresolved, turn: text })(value, at) };
    case "stop_result": return { type: from.type, ...object({
      stop: object({ session: text, turn: text }), result: stopResult,
    })(value, at) };
    case "tab_holds": return { type: from.type, ...object({ host: text, holds: list(activeHold) })(value, at) };
    case "tab_hold": return from.state === "freed"
      ? { type: from.type, state: from.state, key: clear(from.key, "key") } : { type: from.type, ...activeHold(value, at) };
    case "host_result": return { type: from.type, ...object({ request: text, session: text, result: hostResult })(value, at) };
    case "renamed": return { type: from.type, ...object({ session: text, count, label: nullable(text) })(value, at) };
    case "found": return { type: from.type, ...object({ host: text, agents: list(foundAgent) })(value, at) };
    case "activity": return { type: from.type, ...object({ host: text, sessions: list(written) })(value, at) };
    case "adopt": return { type: from.type, ...object({
      request: text, session: text, name: nullable(text), emoji: nullable(text),
    })(value, at) };
    case "ask_unresolved": return { type: from.type, ...object({ request: text, session: text })(value, at) };
    case "decide": return { type: from.type, ...object({ request: text, decision })(value, at) };
    case "restart": return { type: from.type, ...object({ request: text, session: text, apply: flag })(value, at) };
    case "elicit_result": return { type: from.type, ...object({ request: text, answer })(value, at) };
    default: throw new Malformed(`unknown message type ${JSON.stringify(from.type)}`);
  }
}

/**
 * The sessions a message speaks for. A host may only name its own. ono-otp filters the lists of a whole host,
 * and adopt, ask_unresolved and decide answer with an error, since a person can mistype a session.
 */
export function sessionsOf(message: HostMessage): readonly string[] {
  switch (message.type) {
    case "event": return [message.event.session];
    case "stop_result": return [message.stop.session];
    case "received":
    case "composer_refusal":
    case "renamed":
    case "host_result": return [message.session];
    case "composer_refusals":
    case "tab_holds":
    case "found":
    case "activity":
    case "adopt":
    case "ask_unresolved":
    case "decide":
    case "restart":
    case "elicit_result": return [];
    default: return [message.key.session];
  }
}
