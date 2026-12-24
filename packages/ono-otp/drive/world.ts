import { digest } from "./digest.mjs";
import type { CommandResponse, Command, Effect, Event, HostFeature, Input, Lifecycle, State } from "../src/contract";
import { empty, transition } from "#otp/transition";

type Request = Extract<Command, { name: "agents_prompt" | "agents_create" }>;
type RawCommand = Exclude<Command, Request> | {
  [K in Request["name"]]: { name: K; args: Omit<Extract<Request, { name: K }>["args"], "digest"> }
}[Request["name"]];
type RawInput = Exclude<Input, { type: "command" }> | { type: "command"; command: RawCommand };

function withSyncDigest<T extends Parameters<typeof digest>[0]>(args: T) {
  return { ...args, digest: digest(args) };
}

export function prepare(input: RawInput): Input {
  if (input.type !== "command") return input;
  const { command } = input;
  switch (command.name) {
    case "agents_prompt": return { type: "command", command: { name: command.name, args: withSyncDigest(command.args) } };
    case "agents_create": return { type: "command", command: { name: command.name, args: withSyncDigest(command.args) } };
    default: return { type: "command", command };
  }
}

export const HOST = "h";

/** The shipped transition with a clock that only inputs move. Everything observed is read from its state or effects. */
export class World {
  state: State = empty;
  effects: readonly Effect[] = [];
  /** The last input's error code, or null. */
  refused: string | null = null;
  response: CommandResponse | undefined;
  private inputs = 0;
  /** In milliseconds, and how far each input moves it. */
  clock = 0;
  tick = 1000;

  send(input: RawInput): boolean {
    const n = ++this.inputs;
    this.clock += this.tick;
    const result = transition(this.state, prepare(input), { now: this.clock, inputId: `i${n}`, mailboxLimit: 50 });
    this.response = result.ok ? result.value.response : undefined;
    this.refused = result.ok ? null : result.error.code;
    this.effects = result.ok ? result.value.effects : [];
    if (result.ok) this.state = result.value.state;
    return result.ok;
  }

  must(input: RawInput): void {
    if (!this.send(input)) throw new Error(`${input.type} refused: ${this.refused}`);
  }

  command(command: RawCommand): void {
    this.must({ type: "command", command });
  }

  /** Without features, an onod from before there were any. */
  online(host = HOST, features?: readonly HostFeature[]): void {
    this.must({ type: "connection", host: { id: host, online: true, ...(features && { features }) } });
  }

  project(name: string): string {
    this.command({ name: "projects_create", args: { name } });
    return this.newest(this.state.projects);
  }

  open(projectId: string | null, host = HOST): string {
    this.command({
      name: "agents_create",
      args: {
        idempotencyKey: `k${this.inputs}`, harness: "claude", workspace: `file://${host}/w`,
        ...(projectId === null ? {} : { projectId }),
      },
    });
    const session = this.newest(this.state.sessions);
    for (const { request } of this.state.pendingHostCommands.values()) {
      this.must({ type: "host_result", request, session, result: { type: "ok" } });
    }
    return session;
  }

  promote(projectId: string, session: string): void {
    this.command({ name: "projects_orchestrate", args: { projectId, session } });
  }

  /** The next event of a session, as onod numbers them. */
  event(session: string, id: string, event: Lifecycle, skip = 0): Event {
    const sequence = (this.state.sessions.get(session)?.sequence ?? 0) + 1 + skip;
    return { id, session, sequence, event };
  }

  hears(session: string, id: string, event: Lifecycle): void {
    this.must({ type: "event", event: this.event(session, id, event) });
  }

  private newest(map: ReadonlyMap<string, unknown>): string {
    const id = [...map.keys()].at(-1);
    if (id === undefined) throw new Error("nothing was created");
    return id;
  }
}

export const completed = (turn: string): Lifecycle =>
  ({ type: "turn_ended", turn, outcome: "completed", subagents: 0, asked: false });
