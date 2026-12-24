// A View as it arrives. The types are ono-worker's own.
import type { Clear, Host, Placement, Unresolved } from "ono-otp/contract";
import type {
  AdoptableView, ApprovalView, MailView, ProjectView, QuestionView, SessionView, StopView, UnclearedView, UnresolvedView, View, WaitView,
} from "ono-worker/view";
import { END, HARNESS, ROLE, SIGNAL, STATUS, STOP, TAB, VACANCY, WAIT } from "#web/labels";
import { fields, flag, keyOf, list, Malformed, nullable, number, record, text } from "#web/parse";
import type { Parse } from "#web/parse";

const host: Parse<Host> = (value, at) => {
  const get = fields(value, at);
  return { id: get("id", text), online: get("online", flag) };
};

const placement: Parse<Placement> = (value, at) => {
  const from = record(value, at);
  return from.group === undefined ? { splitWith: text(from.splitWith, `${at}.splitWith`) } : { group: text(from.group, `${at}.group`) };
};

const project: Parse<ProjectView> = (value, at) => {
  const get = fields(value, at);
  return {
    id: get("id", text), name: get("name", text), icon: get("icon", text), instructions: get("instructions", text),
    pinned: get("pinned", flag), archived: get("archived", flag), harness: get("harness", nullable(keyOf(HARNESS))),
    placement: get("placement", nullable(placement)), orchestrator: get("orchestrator", nullable(text)),
    vacancyReason: get("vacancyReason", nullable(keyOf(VACANCY))), waiting: get("waiting", number),
  };
};

const ended: Parse<NonNullable<SessionView["ended"]>> = (value, at) => {
  const get = fields(value, at);
  return { reason: get("reason", keyOf(END)), stranded: get("stranded", flag) };
};

const session: Parse<SessionView> = (value, at) => {
  const get = fields(value, at);
  return {
    id: get("id", text), agentId: get("agentId", text), host: get("host", text), name: get("name", text),
    emoji: get("emoji", text), harness: get("harness", keyOf(HARNESS)), workspace: get("workspace", text),
    placement: get("placement", (value, at) => value === undefined ? null : nullable(placement)(value, at)),
    status: get("status", keyOf(STATUS)), role: get("role", keyOf(ROLE)), projectId: get("projectId", nullable(text)),
    createdAt: get("createdAt", number), resumedFrom: get("resumedFrom", nullable(text)), turn: get("turn", nullable(text)),
    subagents: get("subagents", number), ended: get("ended", nullable(ended)), waiting: get("waiting", number),
  };
};

const adoptable: Parse<AdoptableView> = (value, at) => {
  const get = fields(value, at);
  return {
    agentId: get("agentId", text), host: get("host", text), harness: get("harness", keyOf(HARNESS)),
    workspace: get("workspace", nullable(text)), name: get("name", text), emoji: get("emoji", text),
  };
};

const approval: Parse<ApprovalView> = (value, at) => {
  const get = fields(value, at);
  return {
    session: get("session", text), agentId: get("agentId", text), record: get("record", nullable(text)),
    on: get("on", text), eventId: get("eventId", text),
  };
};

const question: Parse<QuestionView> = (value, at) => {
  const get = fields(value, at);
  const base = {
    request: get("request", text), host: get("host", text), session: get("session", nullable(text)),
    askedAt: get("askedAt", number), title: get("title", nullable(text)), message: get("message", text),
  };
  return get("mode", keyOf({ form: null, url: null })) === "url" ? { ...base, mode: "url", url: get("url", text) }
    : { ...base, mode: "form", requestedSchema: get("requestedSchema", nullable(record)) };
};

const from: Parse<MailView["from"]> = (value, at) => {
  const get = fields(value, at);
  const type = get("type", keyOf({ prompt: null, signal: null, wake: null, timer: null }));
  switch (type) {
    case "prompt": return { type };
    case "signal": return { type, worker: get("worker", text), kind: get("kind", keyOf(SIGNAL)) };
    case "timer": return { type, name: get("name", text) };
    case "wake": return { type, workers: get("workers", list(text)) };
  }
};

const mail: Parse<MailView> = (value, at) => {
  const get = fields(value, at);
  return { message: get("message", text), text: get("text", text), createdAt: get("createdAt", number), from: get("from", from) };
};

const attempt: Parse<Unresolved> = (value, at) => {
  const get = fields(value, at);
  return { message: get("message", text), session: get("session", text), attempt: get("attempt", text) };
};

const unresolved: Parse<UnresolvedView> = (value, at) => {
  const get = fields(value, at);
  return {
    ...mail(value, at), key: get("key", attempt), agentId: get("agentId", text), startedAt: get("startedAt", number),
    seen: get("seen", number), hasTurnSince: get("hasTurnSince", flag),
  };
};

const clear: Parse<Clear> = (value, at) => {
  const from = record(value, at);
  const session = text(from.session, `${at}.session`);
  const hold = from.hold === undefined ? null : text(from.hold, `${at}.hold`);
  if (from.attempt !== undefined) {
    const attempt = text(from.attempt, `${at}.attempt`);
    const state = from.state === undefined ? {} : { state: keyOf({ submitted: null, dirty: null })(from.state, `${at}.state`) };
    return { session, attempt, ...state, ...(hold === null ? {} : { hold }) };
  }
  if (hold === null) throw new Malformed(`${at} must name an attempt or a hold`);
  return { session, hold };
};

const uncleared: Parse<UnclearedView> = (value, at) => {
  const get = fields(value, at);
  return {
    session: get("session", text), agentId: get("agentId", text), states: get("states", list(keyOf(TAB))),
    clear: get("clear", clear), clearing: get("clearing", flag), failed: get("failed", flag),
  };
};

const wait: Parse<WaitView> = (value, at) => {
  const get = fields(value, at);
  return {
    session: get("session", text), agentId: get("agentId", text), reason: get("reason", keyOf(WAIT)), since: get("since", number),
  };
};

const stop: Parse<StopView> = (value, at) => {
  const get = fields(value, at);
  return {
    session: get("session", text), agentId: get("agentId", text), turn: get("turn", text),
    requestedAt: get("requestedAt", number), result: get("result", nullable(keyOf(STOP))),
  };
};

export const parseView: Parse<View> = (value, at) => {
  const get = fields(value, at);
  return {
    revision: get("revision", number),
    hosts: get("hosts", list(host)),
    projects: get("projects", list(project)),
    sessions: get("sessions", list(session)),
    // An older worker has none.
    adoptable: get("adoptable", (value, at) => value === undefined ? [] : list(adoptable)(value, at)),
    approvals: get("approvals", list(approval)),
    questions: get("questions", list(question)),
    unresolved: get("unresolved", list(unresolved)),
    uncleared: get("uncleared", list(uncleared)),
    waits: get("waits", list(wait)),
    stops: get("stops", list(stop)),
    retained: get("retained", list((value, at) => ({ ...mail(value, at), expiresAt: fields(value, at)("expiresAt", number) }))),
  };
};
