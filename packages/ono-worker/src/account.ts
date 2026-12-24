// One account: its state, its hosts' connections, and the HTTP interface to both.
import { DurableObject } from "cloudflare:workers";
import type { DurableObjectState, WebSocket } from "@cloudflare/workers-types";
import { adoptionIssue, explainAdoption } from "ono-mcp";
import type {
  Command, ContractError, Effect, HistoryPage, HistoryProblem, HistoryReader, HistoryRequest, HostFeature, Input, Queries, Result, RestartAnswer
} from "ono-otp/contract";
import { introduced, RECHECK_HEADER } from "#worker/access";
import type { Principal } from "#worker/access";
import { LONGEST_CURSOR, parseHistoryReply, Reads } from "#worker/history";
import { Machine } from "#worker/machine";
import type { Applied } from "#worker/machine";
import { handleMcp } from "#worker/mcp";
import { AccountOtp } from "#worker/otp";
import { json, Malformed } from "#worker/parse";
import { answer, clear, CLOSE, decision, FEATURES_HEADER, featuresOf, parseHostMessage, sessionsOf, SILENCE_MS } from "#worker/protocol";
import type { Adopt, Answer, Decision, HostMessage, WorkerMessage } from "#worker/protocol";
import { Questions } from "#worker/questions";
import type { Question } from "#worker/questions";
import { Store } from "#worker/store";
import { unresolvedOf, view } from "#worker/view";
import { restartable, restored } from "ono-otp/restart";

/**
 * Kept with the socket, so it survives hibernation. A host has one socket for control, and one for
 * transcripts while it lets anybody read them. One without a kind is for control, from before there were two.
 */
type Link = Control | History;
type Control = { kind?: "control"; host: string; since: number; retired: boolean };
/** viewer and mcp are what the host last said of who may read, if it has. It decides itself again for each read. */
type History = {
  kind: "history"; host: string; since: number; retired: boolean; said: boolean; viewer: boolean; mcp: boolean;
};

/** Not the name of any host. */
const historyTag = (host: string) => `history:${host}`;

const KEEPALIVE_MS = 25_000;
const ALARM_RETRY_MS = 60_000;
const OPEN = 1;

export class Account extends DurableObject {
  readonly #machine: Machine;
  readonly #reads = new Reads();
  readonly #questions = new Questions();
  /** Wakes every open view stream. */
  readonly #watchers = new Set<() => void>();

  constructor(ctx: DurableObjectState, env: unknown) {
    super(ctx, env);
    this.#machine = new Machine(new Store(ctx.storage));
    ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    // Sockets survive hibernation but not a crash or a deploy, and then nothing reports them closed.
    for (const { id, online } of this.#machine.state.hosts.values()) {
      if (online && !this.#socket(id)) this.#apply({ type: "connection", host: { id, online: false } });
    }
  }

  // ─── HTTP ──────────────────────────────────────────────────────────────────

  async fetch(request: Request): Promise<Response> {
    const principal = introduced(request);
    this.#dropSilent();
    try {
      return await this.#route(request, principal);
    } catch (error) {
      if (error instanceof Malformed) return refuse({ code: "invalid_request", reason: error.message }, 400);
      throw error;
    }
  }

  async #route(request: Request, principal: Principal): Promise<Response> {
    const { pathname } = new URL(request.url);
    const [, asked, kind] = /^\/api\/hosts\/([^/]+)\/(ws|history)$/.exec(pathname) ?? [];
    if (asked !== undefined) {
      if (principal.role !== "host" || principal.host !== asked) return refuse({ code: "forbidden" }, 403);
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") return refuse({ code: "upgrade_required" }, 426);
      if (kind === "history") return this.#connectHistory(principal.host);
      return this.#connect(principal.host, featuresOf(request.headers.get(FEATURES_HEADER)));
    }
    if (principal.role === "host") return refuse({ code: "forbidden" }, 403);
    if (pathname === "/mcp") return this.#mcp(request, principal.role);
    // The rest are a person's decisions, which an agent's token must not make.
    if (principal.role !== "viewer") return refuse({ code: "forbidden" }, 403);

    const [, question] = /^\/api\/questions\/([^/]+)$/.exec(pathname) ?? [];
    switch (`${request.method} ${question === undefined ? pathname : "/api/questions"}`) {
      case "GET /api/view": return Response.json(this.#view(), { headers: { "cache-control": "no-store" } });
      case "GET /api/view/stream": return this.#stream();
      case "POST /api/settle": return this.#decide({ type: "settle", settle: decision(await body(request), "body") });
      case "POST /api/clear": return this.#decide({ type: "clear", clear: clear(await body(request), "body") });
      case "POST /api/questions": {
        const given = answer(await body(request), "body");
        return this.#answer(question ?? "", given) ? Response.json({ ok: true }) : refuse({ code: "already_answered" }, 409);
      }
      default: return refuse({ code: "not_found" }, 404);
    }
  }

  async #mcp(request: Request, reader: HistoryReader): Promise<Response> {
    let hasText = false;
    const response = await handleMcp(request, new AccountOtp({
      machine: this.#machine,
      run: command => this.#apply({ type: "command", command }),
      ask: command => this.#ask(command),
      history: async args => {
        const page = await this.#history(reader, args);
        hasText = page.ok;
        return page;
      },
    }));
    if (hasText) response.headers.set(RECHECK_HEADER, "1");
    return response;
  }

  #decide(input: Input): Response {
    const result = this.#apply(input);
    return result.ok ? Response.json({ ok: true }) : refuse(result.error, result.error.code === "not_found" ? 404 : 409);
  }

  #view() {
    return view(this.#machine.state, this.#questions.open);
  }

  /** A complete view at once and after every change. A slow reader skips to the newest one. */
  #stream(): Response {
    const bytes = new TextEncoder();
    let sent = "";
    let isStale = true;
    let wake = () => {};
    const watcher = () => {
      isStale = true;
      wake();
    };
    this.#watchers.add(watcher);
    const stream = new ReadableStream<Uint8Array>({
      pull: async controller => {
        while (true) {
          if (!isStale) {
            await new Promise<void>(resolve => {
              const timer = setTimeout(resolve, KEEPALIVE_MS);
              wake = () => {
                clearTimeout(timer);
                resolve();
              };
            });
          }
          if (!isStale) return controller.enqueue(bytes.encode(": still here\n\n"));
          isStale = false;
          const next = JSON.stringify(this.#view());
          if (next === sent) continue;
          sent = next;
          return controller.enqueue(bytes.encode(`event: view\ndata: ${next}\n\n`));
        }
      },
      cancel: () => {
        this.#watchers.delete(watcher);
        wake();
      },
    });
    return new Response(stream, { headers: { "content-type": "text/event-stream", "cache-control": "no-store" } });
  }

  #changed(): void {
    for (const wake of this.#watchers) wake();
  }

  // ─── Questions ─────────────────────────────────────────────────────────────

  async #ask(command: Extract<Command, { name: "elicitation_create" }>): Promise<Result<Answer>> {
    const applied = this.#apply({ type: "command", command });
    if (!applied.ok) return applied;
    const asked = applied.value.effects.find(effect => effect.type === "elicit");
    if (!asked) return { ok: false, error: { code: "unavailable", reason: "The question was not asked." } };
    const question: Question = { ...asked, request: applied.value.inputId, askedAt: Date.now() };
    const answered = this.#questions.ask(question);
    this.#sendQuestion(question);
    this.#changed();
    const value = await answered;
    this.#send(question.host, { type: "elicit_closed", request: question.request });
    this.#changed();
    return { ok: true, value };
  }

  #sendQuestion({ type, host, command, request }: Question): void {
    this.#send(host, { type, host, command, request });
  }

  #answer(request: string, given: Answer): boolean {
    return this.#questions.answer(request, given);
  }

  // ─── Hosts ─────────────────────────────────────────────────────────────────

  #connect(host: string, features: readonly HostFeature[]): Response {
    const { 0: client, 1: server } = new WebSocketPair();
    const old = this.#socket(host);
    if (old) this.#retire(old, CLOSE.replaced, "This host connected again.");
    this.ctx.acceptWebSocket(server, [host]);
    server.serializeAttachment({ kind: "control", host, since: Date.now(), retired: false } satisfies Link);
    try {
      // Sends everything without an answer again, before the host says anything.
      this.#apply({ type: "connection", host: { id: host, online: true, features } });
    } catch (error) {
      this.#retire(server, 1011, "The connection could not be stored.");
      throw error;
    }
    for (const question of this.#questions.open) {
      if (question.host === host) this.#sendQuestion(question);
    }
    return new Response(null, { status: 101, webSocket: client });
  }

  webSocketMessage(socket: WebSocket, data: string | ArrayBuffer): void {
    const link = linkOf(socket);
    // What a replaced connection still says, the new one says again.
    if (link.retired) return;
    try {
      if (typeof data !== "string") throw new Malformed("the message must be text");
      if (link.kind === "history") return this.#hearHistory(socket, link, data);
      this.#hear(socket, link.host, parseHostMessage(data));
    } catch (error) {
      if (!(error instanceof Malformed)) throw error;
      this.#disconnect(socket, CLOSE.malformed, error.message);
    }
  }

  webSocketClose(socket: WebSocket): void {
    this.#disconnect(socket, 1000, "");
  }

  webSocketError(socket: WebSocket): void {
    this.#disconnect(socket, 1011, "");
  }

  #hear(socket: WebSocket, host: string, message: HostMessage): void {
    // Anybody could be meant by a list of agents for another host, so nobody is.
    if (message.type === "found" && message.host !== host) return;
    const isForeign = (session: string) => (this.#machine.state.sessions.get(session)?.host ?? host) !== host;
    // The session of a command can be erased before its answer, so the command says whose it is.
    const asked = message.type === "host_result" ? this.#machine.state.pendingHostCommands.get(message.request)?.host : undefined;
    if (sessionsOf(message).some(isForeign) || ("host" in message && message.host !== host)
      || (asked !== undefined && asked !== host)) {
      this.#disconnect(socket, CLOSE.forbidden, "That session is on another host.");
      return;
    }
    if (message.type === "elicit_result") {
      const asked = this.#questions.open.find(({ request }) => request === message.request);
      if (asked?.host === host) this.#answer(message.request, message.answer);
      return;
    }
    if (message.type === "adopt") {
      send(socket, { type: "adopt_result", request: message.request, error: this.#adopt(host, message) });
      return;
    }
    if (message.type === "ask_unresolved") {
      const prompts = this.#isOn(host, message.session) ? unresolvedOf(this.#machine.state, message.session) : null;
      send(socket, { type: "unresolved_list", request: message.request, prompts });
      return;
    }
    if (message.type === "decide") {
      send(socket, { type: "decide_result", request: message.request, error: this.#settle(host, message.decision) });
      return;
    }
    if (message.type === "restart") {
      const answer = this.#restart(host, message.session, message.apply);
      send(socket, { type: "restart_result", request: message.request, ...answer });
      return;
    }
    const result = this.#apply(message, socket);
    // Reports are never refused, only events are.
    if (!result.ok && message.type === "event") {
      send(socket, { type: "refused", session: message.event.session, id: message.event.id, error: result.error });
    }
  }

  /** For `ono adopt`. What a person got wrong is an answer, and no reason to close the connection. */
  #adopt(host: string, { session, name, emoji }: Adopt): string | null {
    const names = { ...(name !== null && { name }), ...(emoji !== null && { emoji }) };
    const issue = adoptionIssue(names);
    if (issue !== null) return issue;
    const result = this.#apply({ type: "command", command: { name: "agents_adopt", args: { host, agentId: session, ...names } } });
    return result.ok ? null : explainAdoption(result.error);
  }

  /**
   * For `ono settle`. That a person decided is for onod to check, as it is for the answer to a question. A host
   * decides only about its own sessions, and an `mcp` token has no way here.
   */
  #settle(host: string, settle: Decision): string | null {
    if (!this.#isOn(host, settle.session)) return "There is no such session on this machine.";
    return this.#apply({ type: "settle", settle }).ok ? null : "Nobody has to decide about this prompt any more.";
  }

  /** For `ono restart`. A host restarts only its own sessions, and an `mcp` token has no way here. */
  #restart(host: string, session: string, apply: boolean): RestartAnswer {
    if (!this.#isOn(host, session)) return { successor: null, role: "unknown", error: "There is no such session on this machine." };
    if (!apply) {
      // Once it has ended, what onod asks is what has become of it.
      const { state } = this.#machine;
      return state.sessions.get(session)?.ended ? restored(state, session) : restartable(state, session);
    }
    const result = this.#apply({ type: "restart", session });
    if (result.ok) return restored(this.#machine.state, session);
    const { error } = result;
    const why = "reason" in error && typeof error.reason === "string" ? error.reason : `The worker refused: ${error.code}.`;
    return { ...restored(this.#machine.state, session), error: why };
  }

  #isOn(host: string, session: string): boolean {
    return this.#machine.state.sessions.get(session)?.host === host;
  }

  #socket(host: string): WebSocket | undefined {
    return this.ctx.getWebSockets(host).find(socket => socket.readyState === OPEN && !linkOf(socket).retired);
  }

  /** Nothing it says counts any more, not even its closing. */
  #retire(socket: WebSocket, code: number, reason: string): void {
    socket.serializeAttachment({ ...linkOf(socket), retired: true } satisfies Link);
    // The protocol allows 123 bytes. Parts of a reason can come from the host.
    const short = [...reason].filter(char => char >= " " && char <= "~").slice(0, 120).join("");
    try {
      socket.close(code, short);
    } catch {
      // Closed already.
    }
  }

  #disconnect(socket: WebSocket, code: number, reason: string): void {
    const { kind, host, retired } = linkOf(socket);
    if (retired) return;
    this.#retire(socket, code, reason);
    // The host itself is as online as before.
    if (kind === "history") return this.#reads.drop(host);
    // One that was already closing when the host connected again is reported late.
    if (this.#socket(host)) return;
    this.#apply({ type: "connection", host: { id: host, online: false } });
  }

  /** A machine that went to sleep closes nothing. Looked at whenever someone is about to rely on it. */
  #dropSilent(): void {
    const limit = Date.now() - SILENCE_MS;
    for (const socket of this.ctx.getWebSockets()) {
      const heard = this.ctx.getWebSocketAutoResponseTimestamp(socket)?.getTime() ?? 0;
      if (Math.max(heard, linkOf(socket).since) < limit) this.#disconnect(socket, CLOSE.silent, "No ping.");
    }
  }

  // ─── Transcripts ───────────────────────────────────────────────────────────

  #connectHistory(host: string): Response {
    const { 0: client, 1: server } = new WebSocketPair();
    const old = this.#historySocket(host);
    if (old) this.#disconnect(old, CLOSE.replaced, "This host connected again.");
    this.ctx.acceptWebSocket(server, [historyTag(host)]);
    // Nobody may read before the host has said who.
    server.serializeAttachment({ kind: "history", host, since: Date.now(), retired: false, said: false, viewer: false, mcp: false } satisfies Link);
    return new Response(null, { status: 101, webSocket: client });
  }

  #historySocket(host: string): WebSocket | undefined {
    return this.ctx.getWebSockets(historyTag(host)).find(socket => socket.readyState === OPEN && !linkOf(socket).retired);
  }

  #hearHistory(socket: WebSocket, link: History, data: string): void {
    const reply = parseHistoryReply(data);
    if (reply.type !== "hello") return this.#reads.answer(link.host, reply);
    const { viewer, mcp } = reply;
    socket.serializeAttachment({ ...link, said: true, viewer, mcp } satisfies Link);
  }

  /** From the host, for this one answer. */
  async #history(reader: HistoryReader, args: Queries["agents_history"]["args"]): Promise<Result<HistoryPage>> {
    const no = (reason: HistoryProblem): Result<never> => ({ ok: false, error: { code: "history", reason } });
    const gone: Result<never> = { ok: false, error: { code: "not_found", resource: "session", id: args.agentId } };
    const { agentId, turnId = null, from = "end", cursor = null, limit = 50 } = args;
    const session = this.#machine.state.sessions.get(agentId);
    if (!session) return gone;
    // Why there is no connection for transcripts.
    const away = () => no(this.#machine.state.hosts.get(session.host)?.online === true ? "unconnected" : "offline");
    const socket = this.#historySocket(session.host);
    const before = socket && linkOf(socket);
    if (!socket || (before?.kind === "history" && !before.said)) return away();
    const isAllowed = () => {
      const link = linkOf(socket);
      return link.kind === "history" && link[reader];
    };
    if (!isAllowed()) return no("denied");
    if (cursor !== null && cursor.length > LONGEST_CURSOR) return no("stale_cursor");
    const answered = await this.#reads.ask(session.host, { reader, session: agentId, turn: turnId, from, cursor, limit },
      request => send(socket, request));
    if (answered.type === "problem") return answered.reason === "offline" ? away() : no(answered.reason);
    // Things may have changed while the host was reading.
    const { sessions, submissions } = this.#machine.state;
    if (!sessions.has(agentId)) return gone;
    if (linkOf(socket).retired) return away();
    if (!isAllowed()) return no("denied");
    const { items, cursor: next, partial } = answered.page;
    return { ok: true, value: { cursor: next, partial, items: items.map(({ turn, message, ...item }) => {
      const submission = message === null ? undefined : submissions.get(message);
      // One that was sent to another agent, such as the one that this one resumes, is not found under this one.
      return { ...item, turnId: turn, submissionId: submission?.agentId === agentId ? submission.id : null };
    }) } };
  }

  // ─── Inputs and effects ────────────────────────────────────────────────────

  /** The runtime gives up after a few failures, and an account that nothing else happens in would have no alarm again. */
  async alarm(): Promise<void> {
    try {
      this.#dropSilent();
      this.#apply({ type: "alarm" });
    } catch (error) {
      console.error("The alarm failed and is set again.", error);
      await this.ctx.storage.setAlarm(Date.now() + ALARM_RETRY_MS);
    }
  }

  #apply(input: Input, from?: WebSocket): Result<Applied> {
    const result = this.#machine.apply(input, applied => {
      for (const effect of applied.effects) this.#carryOut(effect, applied, from);
    });
    if (result.ok) this.#changed();
    return result;
  }

  /**
   * To the host's socket, or nowhere. A message lost with its connection is not lost for good: the state
   * keeps it until the host has answered, and #connect sends it again. onod repeats what was not acknowledged.
   */
  #carryOut(effect: Effect, { before, state }: Applied, from: WebSocket | undefined): void {
    const toSession = (session: string, message: WorkerMessage) => {
      const host = (state.sessions.get(session) ?? before.sessions.get(session))?.host;
      if (host !== undefined) this.#send(host, message);
    };
    switch (effect.type) {
      // Stored with the state.
      case "alarm": return;
      // #ask sends it, with the ID the answer needs.
      case "elicit": return;
      // To whoever reported it. The session may be erased by now.
      case "ack_event":
      case "ack_unresolved": return from && send(from, effect);
      case "hello":
      case "host_command": return this.#send(effect.host, effect);
      case "assign":
      case "name": return toSession(effect.session, effect);
      case "stop": return toSession(effect.stop.session, effect);
      case "deliver": return toSession(effect.delivery.session, effect);
      case "confirm": return toSession(effect.key.session, effect);
      case "settle": return toSession(effect.settle.session, effect);
      case "clear": return toSession(effect.clear.session, effect);
    }
  }

  #send(host: string, message: WorkerMessage): void {
    const socket = this.#socket(host);
    if (socket) send(socket, message);
  }
}

function linkOf(socket: WebSocket): Link {
  const link: Link = socket.deserializeAttachment();
  return link;
}

function send(socket: WebSocket, message: WorkerMessage | HistoryRequest): void {
  try {
    socket.send(JSON.stringify(message));
  } catch {
    // It is closing. webSocketClose follows, and the next connection starts over.
  }
}

async function body(request: Request): Promise<unknown> {
  return json(await request.text());
}

type Refused = ContractError | { code: "forbidden" | "not_found" | "upgrade_required" | "already_answered" }
  | { code: "invalid_request"; reason: string };

function refuse(error: Refused, status: number): Response {
  return Response.json({ error }, { status });
}
