import type { ActiveHold, AttemptKey, Lifecycle, Placement, SettleAction, StopResult, Unresolved } from "../src/contract";
import { recipient } from "#otp/draft";
import { cancelled, sessionStatus } from "#otp/queries";
import { restartable, restored } from "#otp/restart";
import { completed, HOST, World } from "#drive/world";

/**
 * Each fixture maps a model's steps to inputs and ono-otp's state back to the model's. It holds names and
 * what the simulated host knows, never a copy of ono-otp's state. False means that the host could not
 * have sent this step.
 */
export type Fixture = { step(action: string, args: readonly Json[]): boolean; snapshot(): Json };
export type Json = string | number | boolean | null | readonly Json[] | { readonly [key: string]: Json };

function text(value: Json | undefined): string {
  if (typeof value !== "string") throw new Error(`expected a name, got ${JSON.stringify(value)}`);
  return value;
}
function int(value: Json | undefined): number {
  if (typeof value !== "number") throw new Error(`expected a number, got ${JSON.stringify(value)}`);
  return value;
}
/** Spock writes a variant with a payload as an object with one key. */
function variant(value: Json | undefined): [string, Json] {
  if (typeof value === "string") return [value, null];
  if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("expected a variant");
  const [entry] = Object.entries(value);
  if (!entry) throw new Error("expected a variant");
  return entry;
}
const some = (value: Json | undefined): Json => value === undefined ? "None" : { Some: value };

/** Names in the model for ids that ono-otp allocates. */
class Names {
  private readonly ids = new Map<string, string>();
  add(name: string, id: string): void { this.ids.set(name, id); }
  names(): string[] { return [...this.ids.keys()]; }
  id(name: Json | undefined): string {
    const id = this.ids.get(text(name));
    if (id === undefined) throw new Error(`unknown name ${JSON.stringify(name)}`);
    return id;
  }
  of(id: string): string {
    const found = [...this.ids].find(([, other]) => other === id);
    if (!found) throw new Error(`unknown id ${id}`);
    return found[0];
  }
}

const ended = (reason: "normal" | "crashed", stranded: boolean): Lifecycle =>
  ({ type: "ended", reason, stranded, evidence: null });

// ─── mailbox.spock ───────────────────────────────────────────────────────────

function mailbox(): Fixture {
  const world = new World();
  world.online();
  const project = world.project("p");
  const sessions = new Names();
  for (const name of ["s1", "s2", "s3"]) sessions.add(name, world.open(project));
  let answer = "Accepted";
  let others = 0;

  // The host's own memory: which events it logged, for resending and for numbering turns.
  const log = new Map<string, Parameters<World["must"]>[0]>();
  const turn = (name: string) =>
    [...log.keys()].filter(id => id.startsWith(`${name}/`) && id.endsWith("/Completed")).length + 1;
  const name = (session: string, kind: string) => `${session}/${turn(session)}/${kind}`;
  const signal = (id: string): Json => {
    const [worker = "", number, kind = ""] = id.split("/");
    return { worker, turn: Number(number), kind };
  };
  const phase = (session: string): string => {
    const now = world.state.sessions.get(sessions.id(session));
    if (!now) return "Missing";
    if (now.activeTurn === null) return now.ended ? "Ended" : "Resting";
    return now.blocks.size ? "Blocked" : "Working";
  };
  const out = (session: string) =>
    world.state.inFlight.find(({ key }) => key.session === sessions.id(session));
  /** A wake names events. Those that still wait are what an answer to it is about. */
  const waiting = (events: readonly string[]) => {
    const waits = new Set(world.state.mailbox.flatMap(({ source }) => source.type === "signal" ? [source.eventId] : []));
    return events.filter(id => waits.has(id)).map(signal);
  };
  const send = (input: Parameters<World["must"]>[0]) => {
    world.send(input);
    answer = { sequence_gap: "Gap", orchestrator_protected: "Protected" }[world.refused ?? ""]
      ?? world.refused ?? "Accepted";
  };
  const hears = (session: string, event: Lifecycle, id = `other${others++}`) => {
    const input = { type: "event" as const, event: world.event(sessions.id(session), id, event) };
    if (id.includes("/")) log.set(id, input);
    send(input);
  };

  return {
    step(action, args) {
      if (action === "resend") {
        const wanted = JSON.stringify(sorted(args[0] ?? null));
        const found = [...log].find(([id]) => JSON.stringify(sorted(signal(id))) === wanted);
        if (!found) return false;
        send(found[1]);
        return true;
      }
      const s = text(args[0]);
      const now = phase(s);
      const pending = out(s);
      switch (action) {
        case "start_turn":
          if (now !== "Resting" || turn(s) > 1) return false;
          hears(s, { type: "working" }, `turn-${s}`);
          return true;
        case "block_on_person":
          if (now !== "Working" || log.has(name(s, "NeedsPerson"))) return false;
          hears(s, { type: "blocked", on: "permission", record: null }, name(s, "NeedsPerson"));
          return true;
        case "person_answers":
          if (now !== "Blocked") return false;
          hears(s, { type: "unblocked", record: null });
          return true;
        case "finish_turn":
          if (now !== "Working") return false;
          hears(s, completed(`turn-${s}`), name(s, "Completed"));
          return true;
        case "become_ready":
          if (now !== "Resting") return false;
          hears(s, { type: "ready" });
          return true;
        case "end_tab":
          if (now === "Ended") return false;
          hears(s, ended(args[1] === true ? "crashed" : "normal", now !== "Resting"), name(s, "Failed"));
          return true;
        case "arrive_early":
          if (now !== "Working") return false;
          // Not logged: the host sends it again in its turn.
          send({ type: "event", event: world.event(sessions.id(s), name(s, "Completed"), completed(`turn-${s}`), 1) });
          return true;
        case "work_after_the_end":
          if (now !== "Ended") return false;
          hears(s, { type: "working" });
          return true;
        case "promote": {
          const session = world.state.sessions.get(sessions.id(s));
          const holder = world.state.projects.get(project)?.orchestrator;
          if (session?.ended || session?.archived) return false;
          if (typeof holder === "object" && holder.session === sessions.id(s)) return false;
          send({ type: "command", command: { name: "projects_orchestrate", args: { projectId: project, session: sessions.id(s) } } });
          return true;
        }
        case "delete_agent":
          if (now === "Ended" || world.state.sessions.get(sessions.id(s))?.archived) return false;
          send({ type: "command", command: { name: "agents_delete", args: { agentId: sessions.id(s), mode: "archive" } } });
          return true;
        case "answer_delivered":
          if (!pending) return false;
          send({ type: "reply", key: pending.key, result: { type: "delivered" } });
          return true;
        case "answer_busy":
          if (!pending) return false;
          send({ type: "reply", key: pending.key, result: { type: "busy", state: "working" } });
          return true;
        default: throw new Error(action);
      }
    },
    snapshot() {
      const { state } = world;
      const holder = state.projects.get(project)?.orchestrator ?? "vacant";
      const which = (test: (id: string) => boolean | undefined) =>
        sessions.names().filter(s => test(sessions.id(s)));
      return {
        phase: sessions.names().map(s => [s, phase(s)]),
        ready: which(id => state.sessions.get(id)?.ready),
        orchestrator: holder === "vacant" ? "None" : { Some: sessions.of(holder.session) },
        deleting: which(id => state.sessions.get(id)?.archived),
        mailbox: state.mailbox.flatMap(({ source }) => source.type === "signal" ? [signal(source.eventId)] : []),
        seen: [...state.seenEvents].filter(id => id.includes("/")).map(signal),
        out: sessions.names().map(s => {
          const source = out(s)?.mail.source;
          return [s, source?.type === "wake" ? waiting(source.events) : []];
        }),
        had: sessions.names().map(s => [s, waiting(state.past
          .filter(({ session, taken }) => taken && session === sessions.id(s)).flatMap(({ events }) => events))]),
        answer,
      };
    },
  };
}

function sorted(value: Json): Json {
  if (typeof value !== "object" || value === null || Array.isArray(value)) return value;
  return Object.fromEntries(Object.entries(value).sort(([a], [b]) => a < b ? -1 : 1));
}

// ─── delivery.spock ──────────────────────────────────────────────────────────

const ACTIONS: Record<string, SettleAction> = { Read: "read", Resend: "resend", Release: "release" };

function delivery(): Fixture {
  const world = new World();
  world.online(HOST, ["recovery"]);
  const project = world.project("p");
  const here = world.open(project);
  const elsewhere = world.open(project);
  world.promote(project, here);
  // Attempts in the order they were first sent. The key is what onod remembers of each.
  const attempts: Unresolved[] = [];
  const whose: string[] = [];
  let others = 0;
  let quiet = true;

  const number = ({ attempt }: { attempt: string }) => attempts.findIndex(key => key.attempt === attempt) + 1;
  const key = (value: Json | undefined): Unresolved | undefined => attempts[int(value) - 1];
  const flight = (message: Json | undefined) =>
    world.state.inFlight.find(({ mail }) => mail.source.type === "prompt" && mail.source.requestId === text(message));
  const unresolved = (message: Json | undefined) =>
    world.state.unresolved.find(({ mail }) => mail.source.type === "prompt" && mail.source.requestId === text(message));
  const holds = () => world.state.projects.get(project)?.orchestrator;
  const isHere = () => {
    const holder = holds();
    return typeof holder === "object" && holder.session === here;
  };
  const dirty = () => world.state.uncleared.find(({ state }) => state === "dirty");
  const send = (input: Parameters<World["must"]>[0]) => {
    world.send(input);
    quiet = false;
    for (const effect of world.effects) {
      if (effect.type !== "deliver" || number(effect.delivery)) continue;
      const { message, session, attempt, text } = effect.delivery;
      attempts.push({ message, session, attempt });
      whose.push(text);
    }
  };
  const room = () => attempts.length < 4;
  const shownAttempt = () => {
    const shown = dirty();
    return shown && "attempt" in shown.key ? number(shown.key) : 0;
  };
  const isOut = ({ attempt }: Unresolved) => world.state.inFlight.some(({ key }) => key.attempt === attempt);
  const isAsked = ({ attempt }: Unresolved) => world.state.unresolved.some(({ key }) => key.attempt === attempt);

  return {
    step(action, args) {
      const pending = typeof args[0] === "string" ? flight(args[0]) : undefined;
      const settling = typeof args[0] === "number" ? key(args[0]) : undefined;
      const isSettling = world.state.pendingSettles.some(({ attempt }) => attempt === settling?.attempt);
      switch (action) {
        case "prompt": {
          const requestId = text(args[0]);
          if ([...world.state.submissions.values()].some(s => s.id === requestId) || !room()) return false;
          send({ type: "command", command: {
            name: "agents_prompt", args: { agentId: isHere() ? here : elsewhere, requestId, text: requestId },
          } });
          return true;
        }
        case "gate_opens":
          if (!room() || dirty() || world.state.pendingSettles.length || world.state.unresolved.length) return false;
          send({ type: "event", event: world.event(here, `e${others++}`, { type: "ready" }) });
          return true;
        case "reconnect":
          send({ type: "connection", host: { id: HOST, online: true, features: ["recovery"] } });
          return true;
        case "taken_late":
          if (!settling || isOut(settling)) return false;
          send({ type: "taken", key: settling });
          return true;
        case "nobody_waits_for_it":
          if (!settling || isSettling || isOut(settling) || isAsked(settling)) return false;
          send({ type: "unresolved", key: settling });
          return true;
        case "composer_refuses":
          send({ type: "composer_refusal", session: here, refused: args[0] === true });
          return true;
        case "answer_delivered":
          if (!pending) return false;
          send({ type: "reply", key: pending.key, result: { type: "delivered" } });
          return true;
        case "answer_busy":
          if (!pending) return false;
          send({ type: "reply", key: pending.key, result: { type: "busy", state: "working" } });
          return true;
        case "answer_unconfirmed":
          if (!pending) return false;
          send(args[1] === true ? { type: "unresolved", key: pending.key }
            : { type: "reply", key: pending.key, result: { type: "busy", state: "unconfirmed" } });
          return true;
        case "settle": {
          const open = unresolved(args[0]);
          const how = ACTIONS[text(args[1])];
          if (!open || !how) return false;
          send({ type: "settle", settle: { ...open.key, action: how, ...(args[2] === true && { seen: 1 }) } });
          return true;
        }
        case "settle_again":
          if (!settling || !isSettling) return false;
          send({ type: "settle", settle: { ...settling, action: "resend" } });
          return true;
        case "settle_arrives":
{
          if (!settling || !isSettling) return false;
          const tab = text(args[1]);
          if (tab !== "Shut" && dirty()) return false;
          if (tab === "Open" && (!room() || world.state.pendingSettles.length > 1 || world.state.unresolved.length)) return false;
          if (tab === "Held") send({ type: "tab_hold", state: "dirty", key: { session: here, attempt: settling.attempt } });
          send({ type: "settled", key: settling, gateOpen: tab === "Open" });
          return true;
        }
        case "tab_frees_itself": {
          const attempt = attempts[shownAttempt() - 1]?.attempt;
          if (attempt === undefined) return false;
          send({ type: "tab_hold", state: "freed", key: { session: here, attempt, state: "dirty" } });
          return true;
        }
        case "person_clears":
          if (!settling) return false;
          send({ type: "clear", clear: { session: here, attempt: settling.attempt } });
          return true;
        case "clear_arrives": {
          const clear = world.state.pendingClears.find(other => "attempt" in other && other.attempt === settling?.attempt);
          if (!clear || !room()) return false;
          const isRest = world.state.pendingSettles.every(({ attempt }) => attempt === settling?.attempt);
          const gateOpen = shownAttempt() === args[0] && isRest && world.state.unresolved.length === 0;
          send({ type: "cleared", key: clear, gateOpen });
          return true;
        }
        case "clear_fails": {
          const clear = world.state.pendingClears.find(other => "attempt" in other && number(other) === shownAttempt());
          if (!clear) return false;
          send({ type: "clear_failed", key: clear });
          return true;
        }
        case "old_attempt_is_freed": {
          const shown = dirty();
          if (!settling || isSettling) return false;
          if (shown && "attempt" in shown.key && shown.key.attempt === settling.attempt) return false;
          send({ type: "tab_hold", state: "freed", key: { session: here, attempt: settling.attempt } });
          return true;
        }
        case "hand_over":
        case "role_returns":
          if (isHere() !== (action === "hand_over") || (action === "role_returns" && !room())) return false;
          send({ type: "command", command: { name: "projects_orchestrate", args: {
            projectId: project, session: action === "hand_over" ? elsewhere : here,
          } } });
          return true;
        default: throw new Error(action);
      }
    },
    snapshot() {
      const { state } = world;
      const typed = quiet ? [] : world.effects.flatMap(effect => effect.type === "deliver" ? [effect.delivery] : []);
      const mail = (message: string): Json => {
        const submission = [...state.submissions.values()].find(s => s.id === message);
        const open = flight(message);
        if (!submission) return "Unsent";
        if (submission.status === "delivered") return { Delivered: number(submission.key) };
        if (submission.status === "unconfirmed") return { Unresolved: number(submission.key) };
        return open ? { Out: number(open.key) } : "Waiting";
      };
      const shown = shownAttempt();
      const decided = [...state.mailbox, ...state.unresolved.map(pending => pending.mail)].filter(({ seen }) => seen);
      return {
        mail: ["m1", "m2"].map(m => [m, mail(m)]),
        asked: [...state.submissions.values()].map(s => s.id),
        mailbox: state.mailbox.map(({ source }) => source.type === "prompt" ? source.requestId : "signal"),
        here: isHere(),
        ready: state.sessions.get(here)?.ready ?? false,
        used: attempts.length,
        whose,
        shown: decided.map(({ source }) => source.type === "prompt" ? source.requestId : "signal"),
        dirty: shown,
        settles: state.pendingSettles.map(number),
        clearing: state.pendingClears.flatMap(clear => "attempt" in clear ? [number(clear)] : []),
        failed: shown > 0 && state.failedClears.get(here) === attempts[shown - 1]?.attempt,
        refused: state.refusals.has(here),
        taken: state.pendingConfirmations.map(number),
        typed: typed.map(number),
        typed_seen: typed.some(({ seen }) => seen !== undefined),
        confirming: quiet ? [] : world.effects.flatMap(effect => effect.type === "confirm" ? [number(effect.key)] : []),
        settling: quiet ? [] : world.effects.flatMap(effect => effect.type === "settle" ? [number(effect.settle)] : []),
        answer: world.refused === null ? "Accepted"
          : ["stale_attempt", "stale_clear"].includes(world.refused) ? "Stale" : world.refused,
      };
    },
  };
}

// ─── cancel.spock ────────────────────────────────────────────────────────────

const RESULTS: Record<string, StopResult> = {
  Sent: "sent", Uncertain: "uncertain", Refused: "blocked", Lost: "lost", Over: "already_over",
};
const STOPS: Record<StopResult, string> = {
  sent: "Sent", uncertain: "Uncertain", blocked: "Refused", unavailable: "Refused", lost: "Lost", already_over: "Over",
};

function cancel(): Fixture {
  const outcome = (value?: string | null) => value === "completed" ? "Completed" : value === "unknown" ? "Unknown" : "Open";
  const world = new World();
  world.online();
  const session = world.open(null);
  const prompt = { name: "agents_prompt" as const, args: { agentId: session, requestId: "m", text: "m" } };
  world.command(prompt);
  // onod's count of the turns it announced.
  let turns = 0;
  let others = 0;
  let quiet = true;
  let answer: Json = "Nothing";

  const status = () => world.state.submissions.values().next().value;
  const current = () => world.state.sessions.get(session)?.activeTurn ?? null;
  const key = (): Unresolved | undefined => {
    const now = status();
    return now?.status === "delivered" ? now.key : world.state.inFlight[0]?.key;
  };
  const stops = (turn: number) => world.state.stops.find(({ stop }) => stop.turn === `t${turn}`);
  const send = (input: Parameters<World["must"]>[0]) => {
    world.must(input);
    quiet = false;
    answer = "Nothing";
  };
  const hears = (id: string, event: Lifecycle) => send({ type: "event", event: world.event(session, id, event) });
  const cancels = (submissionId?: string) => {
    send({ type: "command", command: {
      name: "agents_cancel", args: { agentId: session, ...(submissionId ? { submissionId } : {}) },
    } });
    const found = cancelled(world.state, session, submissionId);
    if (found === null) answer = "Pending";
    else if (!found.ok) answer = found.error.code;
    else if (found.value.status === "stop") answer = { Stopping: STOPS[found.value.result] };
    else answer = { cancelled: "WasCancelled", unconfirmed: "WasUnconfirmed", not_linked: "NotLinked" }[found.value.status];
  };

  return {
    step(action, args) {
      const pending = world.state.inFlight[0];
      switch (action) {
        case "gate_opens":
          if (current() !== null || status()?.status !== "queued" || pending) return false;
          hears(`ready${others++}`, { type: "ready" });
          return true;
        case "message_is_taken":
          if (!pending) return false;
          send({ type: "reply", key: pending.key, result: { type: "delivered" } });
          return true;
        case "message_is_given_up":
          if (!pending) return false;
          send({ type: "unresolved", key: pending.key });
          return true;
        case "link_arrives": {
          const about = key();
          if (!about || int(args[0]) > turns) return false;
          send({ type: "turn_linked", key: about, turn: `t${int(args[0])}` });
          return true;
        }
        case "turn_starts":
          if (turns >= 3) return false;
          hears(`t${++turns}`, { type: "working" });
          return true;
        case "turn_ends": {
          const turn = current();
          if (turn === null) return false;
          hears(`end${others++}`, completed(turn));
          return true;
        }
        case "cancel_message":
          cancels("m");
          return true;
        case "cancel_whatever_is_open":
          cancels();
          return true;
        case "stop_is_answered": {
          const turn = int(args[0]);
          const result = RESULTS[text(args[1])];
          const asked = stops(turn);
          if (!asked || !result || (asked.result !== null && asked.result !== "already_over")) return false;
          send({ type: "stop_result", stop: { session, turn: `t${turn}` }, result });
          return true;
        }
        case "reconnect":
          send({ type: "connection", host: { id: "h", online: true } });
          return true;
        default: throw new Error(action);
      }
    },
    snapshot() {
      const now = status();
      const number = (turn: string | null) => turn === null ? 0 : Number(turn.slice(1));
      const message = now?.status === "queued" ? (world.state.inFlight.length ? "Out" : "Queued")
        : { delivered: "Delivered", unconfirmed: "Unconfirmed", cancelled: "Cancelled", busy: "Busy" }[now?.status ?? "busy"];
      return {
        turns,
        current: number(current()),
        message,
        outcome: now?.status === "delivered" ? outcome(now.outcome) : "Open",
        ended: [1, 2, 3].map(t => [t, outcome(world.state.endedTurns.get(session)?.get(`t${t}`))]),
        link: now?.status === "delivered" ? number(now.turn) : 0,
        stops: [1, 2, 3].map(turn => {
          const entry = stops(turn);
          return [turn, !entry ? "Never" : entry.result === null ? "Asked" : STOPS[entry.result]];
        }),
        sent: quiet ? [] : world.effects.flatMap(effect => effect.type === "stop" ? [number(effect.stop.turn)] : []),
        answer,
      };
    },
  };
}

// ─── holds.spock ─────────────────────────────────────────────────────────────

function holds(): Fixture {
  const world = new World();
  const sessions = new Names();
  const hosts = new Map([["s1", "h1"], ["s2", "h1"], ["s3", "h2"]]);
  for (const host of new Set(hosts.values())) world.online(host);
  for (const [name, host] of hosts) sessions.add(name, world.open(null, host));
  const attemptKey = (session: string, id: string): AttemptKey => ({ session, attempt: id });
  const last = (id: string) => Number(id.slice(-1));

  return {
    step(action, args) {
      if (action === "reconnect") {
        const host = text(args[0]);
        const id = int(args[1]);
        const held = (name: string, hold: number): ActiveHold =>
          ({ state: "held", key: { session: sessions.id(name), hold: `hold${hold}` } });
        const own = id ? [...hosts].filter(([, other]) => other === host).map(([name]) => held(name, id)) : [];
        const foreign = args[2] === true
          ? [...hosts].filter(([, other]) => other !== host).slice(0, 1).map(([name]) => held(name, 2)) : [];
        world.must({ type: "tab_holds", host, holds: [...own, ...foreign] });
        return true;
      }
      const session = sessions.id(args[0]);
      switch (action) {
        case "hold_is_set":
          world.must({ type: "tab_hold", state: "held", key: { session, hold: `hold${int(args[1])}` } });
          return true;
        case "hold_is_lifted":
          world.must({ type: "tab_hold", state: "freed", key: { session, hold: `hold${int(args[1])}` } });
          return true;
        case "attempt_is_in_the_way": {
          const [state, id] = variant(args[1]);
          if (state === "Clear") return false;
          world.must({ type: "tab_hold", state: state === "Dirty" ? "dirty" : "submitted", key: attemptKey(session, `a${int(id)}`) });
          return true;
        }
        case "attempt_is_freed":
          world.must({ type: "tab_hold", state: "freed", key: attemptKey(session, `a${int(args[1])}`) });
          return true;
        case "person_clears":
          world.send({ type: "clear", clear: { session, hold: `hold${int(args[1])}` } });
          return true;
        case "end_tab":
          if (world.state.sessions.get(session)?.ended) return false;
          world.hears(session, `end-${session}`, ended("normal", false));
          return true;
        default: throw new Error(action);
      }
    },
    snapshot() {
      const shown = (name: string, isHold: boolean) => world.state.uncleared
        .filter(({ state, key }) => key.session === sessions.id(name) && (state === "held") === isHold);
      const one = (found: readonly ActiveHold[], none: Json, several: Json, show: (hold: ActiveHold) => Json): Json =>
        found.length > 1 ? several : found[0] ? show(found[0]) : none;
      return {
        held: sessions.names().map(s => [s, one(shown(s, true), 0, 3, ({ key }) => "hold" in key ? last(key.hold) : "NoHold")]),
        attempt: sessions.names().map(s => [s, one(shown(s, false), "Clear", "Several", ({ state, key }) =>
          "attempt" in key ? { [state === "dirty" ? "Dirty" : "Submitted"]: last(key.attempt) } : "NoAttempt")]),
        ended: sessions.names().filter(s => world.state.sessions.get(sessions.id(s))?.ended),
        answer: world.refused === null ? "Accepted" : world.refused === "stale_clear" ? "Stale" : world.refused,
      };
    },
  };
}

// ─── blocks.spock ────────────────────────────────────────────────────────────

function blocks(): Fixture {
  const world = new World();
  world.online();
  const project = world.project("p");
  const orchestrator = world.open(project);
  const worker = world.open(project);
  world.promote(project, orchestrator);
  const records = new Map<string, string | null>([["Main", null], ["Other", "hooks"]]);
  let others = 0;
  let turns = 0;
  /** What each event was, for a wake that names one that waits no more. */
  const notes = new Map<string, Json>();

  const count = () => [...world.state.seenEvents].filter(id => id.startsWith("n")).length;
  const now = () => world.state.sessions.get(worker);
  const record = (value: Json | undefined) => records.get(text(value)) ?? null;
  const number = (id: string) => Number(id.slice(1));
  const note = (id: string): Json => notes.get(id) ?? "Unknown";
  const waiting = () => world.state.mailbox.flatMap(({ source }) => source.type === "signal" ? [source.eventId] : []);
  const decide = (action: SettleAction): boolean => {
    const [open] = world.state.unresolved;
    if (!open) return false;
    world.must({ type: "settle", settle: { ...open.key, action } });
    return true;
  };

  return {
    step(action, args) {
      const live = !now()?.ended;
      switch (action) {
        case "block":
          if (!live || count() >= 5) return false;
          notes.set(`n${count() + 1}`, { Block: [text(args[0]), count() + 1] });
          world.hears(worker, `n${count() + 1}`, { type: "blocked", on: "permission", record: record(args[0]) });
          return true;
        case "unblock":
          if (!live || !now()?.blocks.has(record(args[0]))) return false;
          world.hears(worker, `other${others++}`, { type: "unblocked", record: record(args[0]) });
          return true;
        case "finish_turn":
          if (!live || count() >= 5) return false;
          // Two failures in a row that are not alike are never merged, which keeps this drive about blocks.
          notes.set(`n${count() + 1}`, { Outcome: count() + 1 });
          world.hears(worker, `n${count() + 1}`, { type: "turn_ended", turn: "t",
            outcome: turns++ % 2 ? "errored" : "interrupted", asked: false, subagents: 0 });
          return true;
        case "end_tab":
          if (!live) return false;
          world.hears(worker, `other${others++}`, ended("normal", false));
          return true;
        case "give_up": {
          if (!world.state.mailbox.length || world.state.unresolved.length) return false;
          world.hears(orchestrator, `other${others++}`, { type: "ready" });
          const [sent] = world.effects.flatMap(effect => effect.type === "deliver" ? [effect.delivery] : []);
          if (!sent) throw new Error("nothing was delivered");
          const { message, session, attempt } = sent;
          world.must({ type: "unresolved", key: { message, session, attempt } });
          return true;
        }
        case "release": return decide("release");
        case "read": return decide("read");
        default: throw new Error(action);
      }
    },
    snapshot() {
      const open = world.state.unresolved[0]?.mail.source;
      const again = new Set(world.state.past.flatMap(past => past.again));
      return {
        count: count(),
        blocked: [...records].map(([name, id]) => [name, number(now()?.blocks.get(id)?.eventId ?? "n0")]),
        mailbox: waiting().map(note),
        told: waiting().filter(id => again.has(id)).map(note),
        asked: some(open?.type === "wake" ? open.events.map(note) : undefined),
        ended: Boolean(now()?.ended),
      };
    },
  };
}

// ─── drive/restart.spock ─────────────────────────────────────────────────────

function restart(): Fixture {
  const world = new World();
  world.online();
  const project = world.project("p");
  const old = world.open(project);
  world.promote(project, old);
  const other = world.open(project);
  let answer = "Nothing";
  let refused = false;
  let tries = 0;

  const resumers = () => [...world.state.sessions.values()]
    .filter(({ resumedFrom, ended }) => resumedFrom === old && !ended).map(({ id }) => id);
  const holder = () => {
    const role = world.state.projects.get(project)?.orchestrator;
    return role === undefined || role === "vacant" ? null : role.session;
  };
  const role = () => {
    const now = holder();
    return now === null ? "Vacant" : now === old ? "Old" : now === other ? "Another" : "Successor";
  };
  const opens = () => {
    for (const { request, command } of [...world.state.pendingHostCommands.values()]) {
      const session = command.name === "agents_wake" ? resumers().at(-1) : undefined;
      if (session !== undefined) world.send({ type: "host_result", request, session, result: { type: "ok" } });
    }
  };
  const undecided = () => world.state.unresolved.find(({ mail }) => mail.source.type === "prompt");
  const prompt = () => {
    if (!world.state.submissions.size) return "Unsent";
    if (undecided()) return "Undecided";
    return world.state.mailbox.some(({ source }) => source.type === "prompt") ? "WaitsAgain" : "Read";
  };
  /** onod types it, and gives up before a hook says that the agent has it. */
  const giveUpOnPrompt = () => {
    world.hears(old, `ready${tries}`, { type: "ready" });
    world.command({ name: "agents_prompt", args: { agentId: old, requestId: "prompt", text: "go" } });
    const [sent] = world.effects.flatMap(effect => effect.type === "deliver" ? [effect.delivery] : []);
    if (!sent) throw new Error("the prompt was not sent");
    const { message, session, attempt } = sent;
    world.must({ type: "unresolved", key: { message, session, attempt } });
  };
  const end = (session: string) =>
    world.must({ type: "event", event: world.event(session, `${session}/end${tries}`, ended("normal", false)) });
  const named = { same: "Same", other: "Other", vacant: "NoHolder", new: "New", unknown: "Nothing" } as const;

  return {
    step(action) {
      tries += 1;
      const open = world.state.sessions.get(old)?.ended === null;
      const is = role();
      const asked = undecided();
      let next: [string, boolean] = ["Nothing", false];
      if (action === "tab_ends" && open) end(old);
      else if (action === "someone_else_takes_the_role" && (is === "Old" || is === "Vacant")) world.promote(project, other);
      else if (action === "someone_wakes_it" && !open && resumers().length === 0) {
        world.command({ name: "agents_wake", args: { agentId: old } });
        opens();
      } else if (action === "the_new_tab_ends" && resumers().length === 1) end(resumers()[0]!);
      else if (action === "a_prompt_is_unconfirmed" && is === "Old" && prompt() === "Unsent") giveUpOnPrompt();
      else if (action === "a_person_decides" && asked) world.must({ type: "settle", settle: { ...asked.key, action: "read" } });
      else if (action === "ask") {
        const said = restartable(world.state, old);
        next = [named[said.role], said.error !== null];
      } else if (action === "restore") {
        if (world.send({ type: "restart", session: old })) {
          opens();
          next = [named[restored(world.state, old).role], false];
        } else next = ["Nothing", true];
      } else return false;
      [answer, refused] = next;
      return true;
    },
    snapshot() {
      const sessions = resumers();
      return {
        ended: world.state.sessions.get(old)?.ended !== null,
        demoted: world.state.sessions.get(old)?.assignment.role !== "orchestrator",
        role: role(),
        resumed: sessions.length,
        supervises_itself: [...world.state.supervisions.values()]
          .some(({ worker }) => sessions.includes(worker) && worker === holder()),
        prompt: prompt(),
        answer,
        refused,
      };
    },
  };
}

// ─── resting.spock ───────────────────────────────────────────────────────────

function resting(): Fixture {
  const world = new World();
  world.online();
  const project = world.project("p");
  const worker = world.open(project);
  const successor = world.open(project);
  world.promote(project, worker);
  world.command({ name: "agents_supervise", args: { worker, supervisor: world.open(null) } });
  let turn: string | null = null;
  let isResting = false;
  let reportedTurn: string | null = null;
  let count = 0;
  /** What the last step has made: events, and what went to the host. */
  let heard: string[] = [];
  let sent: string[] = [];
  let answer = "Nothing";

  /** The attempt that onod has not answered. One that came too late stays in flight, and is repeated. */
  let out: Unresolved | null = null;

  const note = () => {
    let isFirst = true;
    for (const effect of world.effects) {
      sent.push(effect.type);
      if (effect.type !== "deliver" || effect.delivery.session !== worker) continue;
      // After the next prompt, an earlier one that came too late is asked about again. onod is busy with the first.
      if (isFirst) out = { message: effect.delivery.message, session: worker, attempt: effect.delivery.attempt };
      isFirst = false;
    }
  };
  const hears = (event: Lifecycle) => {
    const id = `e${++count}`;
    world.hears(worker, id, event);
    heard.push(id);
    note();
    return id;
  };
  const session = () => {
    const now = world.state.sessions.get(worker);
    if (!now) throw new Error("the worker is gone");
    return now;
  };
  const isReported = () => turn !== null && reportedTurn === turn;
  const hasRole = () => world.state.sessions.get(worker)?.assignment.role === "orchestrator";
  const waiting = () => world.state.mailbox.filter(({ source, message, target }) =>
    source.type === "prompt" && message !== out?.message && recipient(world.state, target) === worker);
  const attempt = () => world.state.inFlight.find(({ key }) => key.attempt === out?.attempt);
  const isIts = () => {
    const sent = attempt();
    return sent !== undefined && recipient(world.state, sent.mail.target) === worker;
  };
  const ownText = () => world.state.uncleared.find(({ key }) => key.session === worker);
  const shut = () => ownText() ? "Ours" : world.state.refusals.has(worker) ? "Draft" : "Open";
  const isRefused = (refused: boolean) => {
    world.must({ type: "composer_refusal", session: worker, refused });
    note();
  };
  hears({ type: "ready" });
  heard = [];

  return {
    step(action, [interrupts]) {
      const works = turn !== null && !isResting;
      const pending = out;
      const before = { heard, sent, answer };
      heard = [];
      sent = [];
      answer = "Nothing";
      if (action === "asks" && waiting().length < 2) {
        world.command({ name: "agents_prompt", args: {
          agentId: worker, requestId: `r${++count}`, text: "go", ...(interrupts === true && { delivery: "interrupt" }),
        } });
        note();
      } else if (action === "turn_begins" && turn === null) {
        turn = hears({ type: "working" });
        isResting = false;
        if (shut() === "Draft") isRefused(false);
      } else if (action === "cancels") {
        world.command({ name: "agents_cancel", args: { agentId: worker } });
        note();
        const now = cancelled(world.state, worker);
        if (now && !now.ok) throw new Error("the cancel was refused");
        answer = now === null ? "Asked" : now.value.status === "not_linked" ? "NoTurn"
          : now.value.status === "stop" && now.value.result === "unavailable" ? "Unavailable" : now.value.status;
      } else if (action === "comes_to_rest" && works && !pending) {
        isResting = true;
        hears({ type: "ready" });
      } else if (action === "goes_on_by_itself" && turn !== null && isResting && shut() !== "Ours") {
        isResting = false;
        hears({ type: "continued", turn });
        if (shut() === "Draft") isRefused(false);
      } else if (action === "a_text_is_in_the_way" && pending && !works) {
        out = null;
        isRefused(true);
        world.must({ type: "reply", key: pending, result: { type: "busy", state: "composer" } });
        note();
      } else if (action === "onod_gives_up" && pending && isIts() && turn !== null && isResting) {
        out = null;
        world.must({ type: "unresolved", key: pending });
        world.must({ type: "settle", settle: { ...pending, action: "release" } });
        world.must({ type: "settled", key: pending, gateOpen: false });
        world.must({ type: "tab_hold", state: "dirty", key: { session: worker, attempt: pending.attempt } });
        note();
      } else if (action === "composer_is_empty_again" && shut() !== "Open") {
        const hold = ownText();
        if (hold) world.must({ type: "tab_hold", state: "freed", key: hold.key });
        else isRefused(false);
        hears({ type: "ready" });
      } else if (action === "a_delete_fails" && !hasRole()) {
        world.command({ name: "agents_delete", args: { agentId: worker, mode: "archive" } });
        const [request] = world.state.pendingHostCommands.keys();
        if (request === undefined) throw new Error("onod was not asked");
        world.must({ type: "host_result", request, session: worker, result: { type: "failed", reason: "no" } });
        note();
      } else if (action === "turn_ends" && turn !== null && works && !pending) {
        hears(completed(turn));
        turn = null;
        hears({ type: "ready" });
      } else if (action === "rest_is_reported" && turn !== null && isResting && !isReported()) {
        reportedTurn = turn;
        hears({ type: "resting", turn });
      } else if (action === "prompt_is_taken" && pending && !works) {
        if (turn !== null) hears(completed(turn));
        turn = hears({ type: "working" });
        isResting = false;
        world.must({ type: "turn_linked", key: pending, turn });
        note();
        out = null;
        world.must({ type: "reply", key: pending, result: { type: "delivered" } });
        note();
      } else if (action === "prompt_comes_too_late" && pending && works) {
        out = null;
        world.must({ type: "reply", key: pending, result: { type: "busy", state: "working" } });
        note();
      } else if (action === "connects_again" && pending) {
        world.online();
        // Earlier ones that came too late are said again as well, and onod is busy with this one.
        sent = world.effects.map(({ type }) => type);
      } else if (action === "role_goes_to_another" && hasRole()) {
        world.promote(project, successor);
        note();
      } else {
        ({ heard, sent, answer } = before);
        return false;
      }
      return true;
    },
    snapshot() {
      const now = session();
      const status = sessionStatus(now);
      const interrupt = attempt()?.mail.delivery === "interrupt" ? attempt() : undefined;
      // One that waits takes in what completes later.
      const signals = world.state.mailbox.flatMap(({ source }) =>
        source.type !== "signal" ? [] : "lines" in source ? source.lines.map(({ eventId }) => eventId) : [source.eventId]);
      return {
        agent: now.activeTurn === null ? "Quiet" : isResting ? "Rests" : "Works",
        ready: status === "idle" && now.ready,
        has_role: hasRole(),
        waits: waiting().length,
        out: out !== null,
        is_its: isIts(),
        urgent: waiting().filter(({ delivery }) => delivery === "interrupt").length,
        out_is_urgent: interrupt !== undefined,
        meant: isIts() && interrupt?.atRestIn !== undefined && interrupt.atRestIn === now.activeTurn,
        shut: shut(),
        stuck: [...world.state.stuck.values()].some(({ worker: id, cause }) => id === worker && cause === "composer"),
        counts: now.silence !== null,
        reported: isReported(),
        stopping: world.state.stops.some(({ stop, result }) => stop.turn === now.activeTurn && result === null),
        gives: sent.includes("deliver"),
        stops: sent.includes("stop"),
        tells: signals.some(id => heard.includes(id)),
        answer,
      };
    },
  };
}

// ─── placement.spock ─────────────────────────────────────────────────────────

function placement(): Fixture {
  const world = new World();
  world.online();
  const projects = new Names();
  // Named so that a project's own group is g1 for p1 and g2 for p2.
  projects.add("p1", world.project("g1"));
  projects.add("p2", world.project("g2"));
  world.command({ name: "projects_update", args: { projectId: projects.id("p2"), placement: { group: "g3" } } });
  let asked: Json = "None";

  const session = () => [...world.state.sessions.values()][0];
  const group = (at: Placement | null | undefined) => some(at?.group);

  return {
    step(action, args) {
      const now = session();
      const owner = now?.assignment.projectId ?? null;
      switch (action) {
        case "spawn": {
          if (now) return false;
          const [kind, wanted] = variant(args[1]);
          world.command({ name: "agents_create", args: {
            idempotencyKey: "k", harness: "claude", workspace: "file://h/w", projectId: projects.id(args[0]),
            ...(kind === "Some" ? { placement: { group: text(wanted) } } : {}),
          } });
          for (const effect of world.effects) {
            if (effect.type !== "host_command" || effect.command.name !== "agents_create") continue;
            asked = group(effect.command.args.placement);
            // onod has to be told the same place that the session shows.
            if ("placement" in effect && effect.placement?.group !== session()?.placement?.group) asked = "Mismatch";
          }
          return true;
        }
        case "refile":
          if (!now || owner === projects.id(args[0])) return false;
          world.command({ name: "projects_move", args: { sessions: [now.id], projectId: projects.id(args[0]) } });
          return true;
        case "leave":
          if (!now || owner === null) return false;
          world.command({ name: "projects_move", args: { sessions: [now.id], projectId: null } });
          return true;
        default: throw new Error(action);
      }
    },
    snapshot() {
      const now = session();
      const owner = now?.assignment.projectId;
      return { owner: some(owner ? projects.of(owner) : undefined), asked, group: group(now?.placement) };
    },
  };
}

export const fixtures: Record<string, () => Fixture> = { mailbox, delivery, cancel, holds, blocks, placement, restart, resting };
