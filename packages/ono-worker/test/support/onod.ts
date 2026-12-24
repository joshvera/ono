// onod as the RFD describes it, with a simulated tab, agent and person. It keeps to the rules that the
// worker relies on: a log until acknowledged, receipts per attempt, one stored answer per request.
import type {
  ActiveHold, Assignment, Clear, Delivery, DeliveryResult, EndReason, Event, Lifecycle, Outcome, Stop, StopResult, Unresolved,
} from "ono-otp/contract";
import type { HostMessage, WorkerMessage } from "../../src/protocol.ts";

type Socket = {
  send(text: string): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: "message", listener: (event: { data: unknown }) => void): void;
  addEventListener(type: "close", listener: (event: { code: number }) => void): void;
};

type Gate =
  | { state: "free" }
  | { state: "typing" | "submitted" | "unconfirmed" | "dirty"; key: Unresolved };

const sameAttempt = (a: Unresolved, b: Unresolved) =>
  a.message === b.message && a.session === b.session && a.attempt === b.attempt;

export class Tab {
  readonly session: string;
  readonly agentId: string;
  readonly #onod: Onod;
  assignment: Assignment | null = null;
  /** Everything pasted, in order, with the role it was pasted under. */
  readonly pasted: { text: string; role: string | undefined; attempt: string; seen: number | undefined }[] = [];
  /** Turns that were stopped with Esc. */
  readonly stopped: string[] = [];
  /** Off: the text stays in the composer until take(). */
  takes = true;
  /** Something of a person's is in the composer. */
  hasDraft = false;
  /** onod has told the worker of the draft. */
  isRefusing = false;
  /** The composer cannot be emptied. */
  isStubborn = false;
  gate: Gate = { state: "free" };
  hold: string | null = null;
  turn: string | null = null;
  ended = false;
  /** What the tab is called in Rex. */
  label: string | null;
  #renames = 0;
  #isTaken = true;
  readonly records = new Set<string | null>();
  #sequence = 0;
  #ids = 0;
  #isIdle = false;
  /** A person started the agent. */
  readonly isByHand: boolean;
  /** Nobody has adopted it, so its events are not kept. */
  isFound: boolean;

  constructor(onod: Onod, session: string, label: string | null, isByHand = false) {
    this.isByHand = isByHand;
    this.isFound = isByHand;
    this.label = label;
    this.#onod = onod;
    this.session = session;
    this.agentId = `${onod.host}:${session}`;
  }

  get texts(): string[] {
    return this.pasted.map(({ text }) => text);
  }

  get isOpen(): boolean {
    return this.#isIdle && this.gate.state === "free" && this.hold === null && this.records.size === 0 && !this.ended
      && !this.isRefusing;
  }

  log(event: Lifecycle): string {
    const id = `${this.session}-e${++this.#ids}`;
    if (!this.isFound) this.#onod.log({ id, session: this.session, sequence: ++this.#sequence, event });
    return id;
  }

  /** The line: the log starts over with what is true now. */
  adopt(): void {
    if (!this.isFound) return;
    this.isFound = false;
    this.#sequence = 0;
    if (this.turn !== null) this.turn = this.log({ type: "working" });
    for (const record of this.records) this.log({ type: "blocked", on: "permission", record });
    if (this.isOpen) this.log({ type: "ready" });
    for (const hold of this.holds()) this.#onod.say({ type: "tab_hold", ...hold });
  }

  // ─── The agent ─────────────────────────────────────────────────────────────

  ready(): void {
    this.#isIdle = true;
    if (this.isOpen) this.log({ type: "ready" });
  }

  /** A turn starts, from our prompt or a person's. */
  work(): string {
    this.#isIdle = false;
    this.turn = this.log({ type: "working" });
    return this.turn;
  }

  finish(outcome: Outcome = "completed"): string {
    const turn = this.turn;
    if (turn === null) throw new Error("no turn is open");
    this.turn = null;
    this.records.delete(null);
    this.log({ type: "turn_ended", turn, outcome, subagents: 0, asked: false });
    this.ready();
    return turn;
  }

  block(record: string | null, on = "permission"): void {
    this.records.add(record);
    this.log({ type: "blocked", on, record });
  }

  unblock(record: string | null): void {
    this.records.delete(record);
    this.log({ type: "unblocked", record });
    if (this.isOpen) this.log({ type: "ready" });
  }

  end(reason: EndReason = "normal", stranded = this.turn !== null): void {
    this.ended = true;
    this.turn = null;
    this.gate = { state: "free" };
    this.hold = null;
    this.log({ type: "ended", reason, stranded, evidence: reason === "crashed" ? { exit_code: 7 } : null });
    if (this.isFound) this.#onod.find();
  }

  /** The prompt hook confirms the attempt in the composer, and its turn starts. */
  take(): string {
    if (this.gate.state !== "typing") throw new Error(`cannot take a prompt while ${this.gate.state}`);
    const { key } = this.gate;
    this.#onod.receipts.set(key.attempt, "taken");
    this.gate = { state: "free" };
    const turn = this.work();
    this.#onod.links.push({ key, turn });
    this.#onod.say({ type: "turn_linked", key, turn });
    return turn;
  }

  /** The prompt of an attempt that onod had given up on comes after all. */
  takeLate(key: Unresolved): void {
    this.#onod.receipts.set(key.attempt, "taken");
    if ((this.gate.state === "unconfirmed" || this.gate.state === "dirty") && sameAttempt(this.gate.key, key)) {
      const wasDirty = this.gate.state === "dirty";
      this.gate = { state: "free" };
      if (wasDirty) this.#freed(key);
    }
    this.#onod.say({ type: "taken", key });
  }

  /** A turn has run in the held tab, and its composer is empty. */
  freeItself(): void {
    const { gate } = this;
    if (gate.state !== "unconfirmed" && gate.state !== "dirty") throw new Error(`cannot free itself while ${gate.state}`);
    this.gate = { state: "free" };
    if (gate.state === "dirty") this.#freed(gate.key);
    this.ready();
  }

  #freed({ session, attempt }: Unresolved): void {
    this.#onod.say({ type: "tab_hold", state: "freed", key: { session, attempt, state: "dirty" } });
  }

  deleteDraft(): void {
    this.hasDraft = false;
    if (!this.isRefusing) return;
    this.isRefusing = false;
    this.#onod.say({ type: "composer_refusal", session: this.session, refused: false });
    this.ready();
  }

  /** Somebody gives the tab another name in Rex. */
  rename(label: string | null): void {
    this.label = label;
    this.#renames += 1;
    this.#isTaken = false;
    this.report();
  }

  /** Waits for an ono-worker that has said it knows renames. */
  report(): void {
    if (this.#isTaken || !this.#onod.isGreeted) return;
    this.#onod.say({ type: "renamed", session: this.session, count: this.#renames, label: this.label });
  }

  // ─── The worker ────────────────────────────────────────────────────────────

  name(label: string | null, taken: number): void {
    if (taken < this.#renames) return;
    this.label = label;
    this.#isTaken = true;
  }

  deliver({ text, seen, ...key }: Delivery): DeliveryResult {
    const receipt = this.#onod.receipts.get(key.attempt);
    if (receipt === "taken") return { type: "delivered" };
    if (receipt === "unconfirmed") return { type: "busy", state: "unconfirmed" };
    if (this.ended) return { type: "session_ended" };
    if (this.gate.state !== "free") return { type: "busy", state: this.gate.state };
    if (this.hold !== null) return { type: "busy", state: "held" };
    if (this.records.size > 0) return { type: "busy", state: "blocked" };
    if (!this.#isIdle) return { type: "busy", state: this.turn === null ? "starting" : "working" };
    if (this.hasDraft) {
      if (!this.isRefusing) this.#onod.say({ type: "composer_refusal", session: this.session, refused: true });
      this.isRefusing = true;
      return { type: "busy", state: "composer" };
    }
    this.pasted.push({ text, role: this.assignment?.role, attempt: key.attempt, seen });
    this.gate = { state: "typing", key };
    this.#onod.receipts.set(key.attempt, "typed");
    return { type: "busy", state: "typing" };
  }

  stop({ turn }: Stop): StopResult {
    if (this.turn !== turn) return "already_over";
    if (this.records.size > 0) return "blocked";
    if (!this.stopped.includes(turn)) this.stopped.push(turn);
    return "sent";
  }

  settle(key: Unresolved): void {
    if (this.gate.state === "unconfirmed" && sameAttempt(this.gate.key, key)) {
      this.gate = { state: "dirty", key };
      this.#onod.say({ type: "tab_hold", state: "dirty", key: { session: key.session, attempt: key.attempt } });
    }
    this.#onod.say({ type: "settled", key, gateOpen: this.isOpen });
  }

  clear(key: Clear): void {
    if (this.isStubborn) return this.#onod.say({ type: "clear_failed", key });
    if ("attempt" in key && (this.gate.state === "dirty" || this.gate.state === "submitted")
      && this.gate.key.attempt === key.attempt && (key.state ?? this.gate.state) === this.gate.state) this.gate = { state: "free" };
    if ("hold" in key && key.hold === this.hold) this.hold = null;
    this.#onod.say({ type: "cleared", key, gateOpen: this.isOpen });
  }

  holds(): ActiveHold[] {
    const { session, gate, hold } = this;
    return [
      ...(gate.state === "dirty" || gate.state === "submitted"
        ? [{ state: gate.state, key: { session, attempt: gate.key.attempt } }] : []),
      ...(hold === null ? [] : [{ state: "held" as const, key: { session, hold } }]),
    ];
  }

  /** An interrupted prompt may be back in the composer. */
  holdOn(): void {
    this.hold = `${this.session}-hold${this.#sequence}`;
    this.#onod.say({ type: "tab_hold", state: "held", key: { session: this.session, hold: this.hold } });
  }
}

export class Onod {
  readonly host: string;
  /** What it says in the handshake that it knows. null is an onod from before there was anything to say. */
  features: string | null = "effort,names,recovery,adopt";
  /** Whether the worker of this connection has said hello. */
  isGreeted = false;
  /** Whether that worker knows adoptions. */
  #isAsked = false;
  readonly tabs = new Map<string, Tab>();
  readonly receipts = new Map<string, "typed" | "taken" | "unconfirmed">();
  readonly links: { key: Unresolved; turn: string }[] = [];
  /** Every message from the worker, over all connections. */
  readonly heard: WorkerMessage[] = [];
  readonly closes: number[] = [];
  /** Set to break the connection right after a message was carried out and before it is answered. */
  breakBeforeAnswering: ((message: WorkerMessage) => boolean) | null = null;
  /** Why Rex refuses to open a tab, if it does. */
  refusal: string | null = null;
  /** Off: host commands are kept back until carryOut(). */
  answers = true;
  #events: Event[] = [];
  readonly #results = new Map<string, HostMessage>();
  #socket: Socket | null = null;

  constructor(host: string) {
    this.host = host;
  }

  tab(session: string): Tab {
    const tab = this.tabs.get(session);
    if (!tab) throw new Error(`no tab for ${session}`);
    return tab;
  }

  get unacknowledged(): readonly Event[] {
    return this.#events;
  }

  /** A person starts an agent in a tab. */
  start(session: string, label: string | null = null): Tab {
    const tab = new Tab(this, session, label, true);
    this.tabs.set(session, tab);
    this.find();
    return tab;
  }

  /** Tells the whole list. */
  find(): void {
    if (!this.#isAsked) return;
    this.say({ type: "found", host: this.host, agents: [...this.tabs.values()].filter(({ isFound, ended }) => isFound && !ended)
      .map(({ session, label }) => ({ session, harness: "claude", workspace: `file://${this.host}/w`, label })) });
  }

  log(event: Event): void {
    this.#events.push(event);
    this.say({ type: "event", event });
  }

  say(message: HostMessage): void {
    this.#socket?.send(JSON.stringify(message));
  }

  raw(text: string): void {
    this.#socket?.send(text);
  }

  // ─── Connections ───────────────────────────────────────────────────────────

  /** What onod reports on every connection. */
  connected(socket: Socket): void {
    this.#socket = socket;
    this.isGreeted = false;
    this.#isAsked = false;
    socket.addEventListener("message", ({ data }) => {
      if (this.#socket !== socket || typeof data !== "string" || data === "pong") return;
      const message: WorkerMessage = JSON.parse(data);
      this.heard.push(message);
      this.hear(message);
    });
    socket.addEventListener("close", ({ code }) => {
      this.closes.push(code);
      if (this.#socket === socket) this.#socket = null;
    });
    this.say({ type: "tab_holds", host: this.host, holds: [...this.tabs.values()].flatMap(tab => tab.holds()) });
    const refusing = [...this.tabs.values()].filter(tab => tab.isRefusing).map(({ session }) => session);
    if (this.features?.includes("recovery")) this.say({ type: "composer_refusals", host: this.host, sessions: refusing });
    for (const event of this.#events) this.say({ type: "event", event });
    for (const tab of this.tabs.values()) {
      if (tab.gate.state === "unconfirmed") this.say({ type: "unresolved", key: tab.gate.key });
    }
    for (const link of this.links) this.say({ type: "turn_linked", ...link });
  }

  disconnect(): void {
    this.#socket?.close(1000, "");
    this.#socket = null;
  }

  /** onod dies and starts again, still offline. A paste that was not confirmed never will be. */
  crash(): void {
    this.disconnect();
    for (const tab of this.tabs.values()) {
      if (tab.gate.state !== "typing") continue;
      this.receipts.set(tab.gate.key.attempt, "unconfirmed");
      tab.gate = { state: "unconfirmed", key: tab.gate.key };
    }
  }

  // ─── Messages ──────────────────────────────────────────────────────────────

  hear(message: WorkerMessage): void {
    switch (message.type) {
      case "hello":
        this.isGreeted = message.features.includes("names");
        for (const tab of this.tabs.values()) {
          if (tab.isByHand && !tab.ended) {
            const known = message.adopted.find(({ session }) => session === tab.session);
            if (!known?.pending) tab.isFound = !known;
          }
          tab.report();
        }
        this.#isAsked = message.features.includes("adopt") && (this.features ?? "").includes("adopt");
        return this.find();
      case "name": return this.tabs.get(message.session)?.name(message.label, message.taken);
      case "assign": {
        const tab = this.tabs.get(message.session);
        if (tab) tab.assignment = message.assignment;
        else this.#early.set(message.session, message.assignment);
        return;
      }
      case "host_command": return this.answers ? this.carryOut(message) : undefined;
      case "deliver": {
        const { text: _text, seen: _seen, ...key } = message.delivery;
        const tab = this.tabs.get(key.session);
        const result: DeliveryResult = tab?.deliver(message.delivery) ?? { type: "session_ended" };
        if (this.breakBeforeAnswering?.(message)) {
          this.breakBeforeAnswering = null;
          // The agent takes the prompt all the same.
          this.disconnect();
        } else this.say({ type: "reply", key, result });
        if (tab?.gate.state === "typing" && tab.takes) tab.take();
        return;
      }
      case "stop": {
        const result = this.tabs.get(message.stop.session)?.stop(message.stop) ?? "already_over";
        return this.say({ type: "stop_result", stop: message.stop, result });
      }
      case "settle": {
        const { action: _action, ...key } = message.settle;
        return this.tabs.get(key.session)?.settle(key);
      }
      case "clear": return this.tabs.get(message.clear.session)?.clear(message.clear);
      case "confirm":
        return this.say({ type: "confirmed", key: message.key, gateOpen: this.tabs.get(message.key.session)?.isOpen ?? false });
      case "ack_event":
        this.#events = this.#events.filter(({ id }) => id !== message.id);
        return;
      case "ack_unresolved":
      case "adopt_result":
      case "elicit":
      case "elicit_closed":
      case "refused": return;
    }
  }

  /** The worker sends an assignment ahead of the command that opens its tab. */
  readonly #early = new Map<string, Assignment>();

  /** Once per request. A repeat gets the stored answer. */
  carryOut(message: Extract<WorkerMessage, { type: "host_command" }>): void {
    const { request, session, command } = message;
    let answer = this.#results.get(request);
    if (!answer) {
      answer = { type: "host_result", request, session, result: { type: "ok" } };
      if (command.name === "agents_create" || command.name === "agents_wake") {
        if (this.refusal === null) {
          const tab = new Tab(this, session, ("label" in message ? message.label : null) ?? null);
          tab.assignment = this.#early.get(session) ?? null;
          this.tabs.set(session, tab);
        } else answer = { ...answer, result: { type: "failed", reason: this.refusal } };
      }
      if (command.name === "agents_adopt") {
        const tab = this.tabs.get(session);
        if (tab && !tab.ended) tab.adopt();
        else answer = { ...answer, result: { type: "failed", reason: "The agent has quit." } };
      }
      this.#results.set(request, answer);
      if (this.breakBeforeAnswering?.(message)) {
        this.breakBeforeAnswering = null;
        return this.disconnect();
      }
      this.say(answer);
      if (command.name === "agents_delete") this.tab(session).end();
      return;
    }
    this.say(answer);
  }
}
