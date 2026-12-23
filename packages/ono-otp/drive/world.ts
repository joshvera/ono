import type { Command, Effect, Event, Input, Lifecycle, State } from "../src/contract";
import { empty, transition } from "#otp/transition";

export const HOST = "h";

/** The shipped transition with a counter for a clock. Everything observed is read from its state or effects. */
export class World {
  state: State = empty;
  effects: readonly Effect[] = [];
  /** The last input's error code, or null. */
  refused: string | null = null;
  private inputs = 0;

  send(input: Input): boolean {
    const n = ++this.inputs;
    const result = transition(this.state, input, { now: n * 1000, inputId: `i${n}`, mailboxLimit: 50 });
    this.refused = result.ok ? null : result.error.code;
    this.effects = result.ok ? result.value.effects : [];
    if (result.ok) this.state = result.value.state;
    return result.ok;
  }

  must(input: Input): void {
    if (!this.send(input)) throw new Error(`${input.type} refused: ${this.refused}`);
  }

  command(command: Command): void {
    this.must({ type: "command", command });
  }

  online(host = HOST): void {
    this.must({ type: "connection", host: { id: host, online: true } });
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
    this.command({ name: "projects_coordinate", args: { projectId, session } });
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
