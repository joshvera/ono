import type { Command, Input, State, Transition } from "./contract";
import { adopt } from "#otp/adoption";
import * as agents from "#otp/agents";
import { schedule, wake } from "#otp/alarm";
import { Draft, notFound, submissionKey, type Refusal } from "#otp/draft";
import { ingest } from "#otp/events";
import * as host from "#otp/host";
import { dispatch } from "#otp/mailbox";
import { pruneTurns } from "#otp/outcomes";
import { restart } from "#otp/restart";
import { submission } from "#otp/queries";
import * as projects from "#otp/projects";
import * as stuck from "#otp/stuck";
import * as timers from "#otp/timers";
import * as waiting from "#otp/waiting";

export const empty: State = {
  revision: 0, hosts: new Map(), found: new Map(), projects: new Map(), sessions: new Map(), supervisions: new Map(), timers: new Map(),
  unplaced: new Map(), origins: new Map(), records: new Map(), endedTurns: new Map(), seenEvents: new Set(), submissions: new Map(), creations: new Map(), mailbox: [], inFlight: [],
  unresolved: [], uncleared: [], stops: [], pendingHostCommands: new Map(), pendingSettles: [],
  pendingClears: [], failedClears: new Map(), refusals: new Map(), pendingConfirmations: [], retained: [],
  past: [], runs: new Map(), doubts: new Map(), windows: new Map(), stuck: new Map(), toldWaits: new Map(), catchingUp: new Map(),
};

/** Pure: the caller persists the state, then carries out the effects in order. */
export const transition: Transition = (state, input, context) => {
  const draft = new Draft(state, context);
  const error = apply(draft, input);
  if (error) return { ok: false, error };
  // Before anything is sent, so that no alert is sent that is over. dispatch then gives up on attempts that are too old.
  stuck.sync(draft);
  dispatch(draft);
  stuck.sync(draft);
  waiting.tidy(draft);
  pruneTurns(draft);
  if (input.type === "command" && input.command.name === "agents_prompt") {
    const { agentId, requestId } = input.command.args;
    const found = submission(draft.next, agentId, requestId);
    if (!found.ok) return found;
    draft.response = {
      submission: found.value, duplicate: submission(state, agentId, requestId).ok,
      waitsBehind: waiting.waitsBehind(draft.next, submissionKey(agentId, requestId)),
    };
  }
  schedule(draft, input.type === "alarm");
  return { ok: true, value: { state: draft.next, effects: draft.effects, ...(draft.response && { response: draft.response }) } };
};

function apply(draft: Draft, input: Input): Refusal {
  switch (input.type) {
    case "command": return run(draft, input.command);
    case "connection": return host.connect(draft, input.host);
    case "event": return ingest(draft, input.event);
    case "reply": return host.reply(draft, input.key, input.result);
    case "unresolved": return host.unresolved(draft, input.key);
    case "settle": return host.settle(draft, input.settle);
    case "clear": return host.clear(draft, input.clear);
    case "restart": return restart(draft, input.session);
    case "alarm":
      wake(draft);
      return undefined;
    default: return host.report(draft, input);
  }
}

function run(draft: Draft, command: Command): Refusal {
  switch (command.name) {
    case "projects_create": return projects.create(draft, command.args);
    case "projects_update": return projects.update(draft, command.args);
    case "projects_move": return projects.move(draft, command.args);
    case "projects_orchestrate": return projects.orchestrate(draft, command.args);
    case "projects_timer_set": return timers.set(draft, command.args);
    case "projects_timer_cancel": return timers.cancel(draft, command.args);
    case "agents_create": return agents.create(draft, command);
    case "agents_adopt": return adopt(draft, command.args);
    case "agents_update": return agents.update(draft, command.args);
    case "agents_configure": return agents.configure(draft, command);
    case "agents_prompt": return agents.prompt(draft, command.args);
    case "agents_cancel": return agents.cancel(draft, command.args);
    case "agents_delete": return agents.remove(draft, command);
    case "agents_wake": return agents.wake(draft, command);
    case "agents_supervise": return agents.watch(draft, command.args);
    case "agents_unsupervise": return agents.unwatch(draft, command.args);
    case "elicitation_create": {
      const { host: named, sessionId } = command.args;
      const target = named ?? (sessionId === undefined ? undefined : draft.next.sessions.get(sessionId)?.host);
      if (target === undefined) {
        return sessionId === undefined ? notFound("host", "") : notFound("session", sessionId);
      }
      const known = draft.next.hosts.get(target);
      if (!known) return notFound("host", target);
      if (!known.online) return { code: "unavailable", reason: `Host ${target} is offline.` };
      draft.effects.push({ type: "elicit", host: target, command });
      return undefined;
    }
  }
}
