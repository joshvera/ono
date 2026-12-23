// One account's ono-otp state, held in memory and in storage. Knows nothing about sockets or HTTP.
import type { CommandResponse, Effect, Input, Result, State, TurnOutcome } from "ono-otp/contract";
import { transition } from "ono-otp/transition";
import type { Store } from "#worker/store";

const MAILBOX_LIMIT = 50;

export type Applied = {
  before: State;
  state: State;
  /** Every ID that this input created starts with it. */
  inputId: string;
  effects: readonly Effect[];
  response?: CommandResponse;
};

type Listener = (input: Input) => void;

export class Machine {
  readonly #store: Store;
  readonly #listeners = new Set<Listener>();
  #state: State;

  constructor(store: Store) {
    this.#store = store;
    this.#state = store.load();
  }

  get state(): State {
    return this.#state;
  }

  /**
   * Stores the next state, hands its effects to carryOut, then tells whoever waits. Without an await in
   * between, no other input sees a half-done one, and the output gate holds every message until the write is on disk.
   */
  apply(input: Input, carryOut: (applied: Applied) => void): Result<Applied> {
    const before = this.#state;
    const inputId = crypto.randomUUID();
    const result = transition(before, input, { now: Date.now(), inputId, mailboxLimit: MAILBOX_LIMIT });
    if (!result.ok) return result;
    const asked = result.value.effects.flatMap(effect => effect.type === "alarm" ? [effect.at] : []);
    this.#store.commit(before, result.value.state, { fired: input.type === "alarm", asked });
    this.#state = result.value.state;
    const applied = { before, inputId, ...result.value };
    carryOut(applied);
    for (const listener of [...this.#listeners]) listener(input);
    return { ok: true, value: applied };
  }

  issue(worker: string, turn: string, request: string, outcome: TurnOutcome): string | undefined {
    const record = `[ono record] worker=${worker} turn=${turn} outcome=${outcome} request=${request} token=${crypto.randomUUID()}`;
    if (/\s/.test(worker + turn + request) || new TextEncoder().encode(record).length > 512) return undefined;
    const expiresAt = Date.now() + 86_400_000;
    const records = new Map(this.#state.records).set(record, { worker, turn, expiresAt });
    const next = { ...this.#state, records };
    this.#store.commit(this.#state, next, { fired: false, asked: [expiresAt] });
    this.#state = next;
    return record;
  }

  /** Asks `look` after every input until it answers. Undefined if it has not by then. */
  until<T>(look: (input: Input) => T | undefined, ms: number): Promise<T | undefined> {
    return new Promise(resolve => {
      const finish = (value: T | undefined) => {
        clearTimeout(timer);
        this.#listeners.delete(listener);
        resolve(value);
      };
      const listener: Listener = input => {
        const found = look(input);
        if (found !== undefined) finish(found);
      };
      const timer = setTimeout(() => finish(undefined), ms);
      this.#listeners.add(listener);
    });
  }
}
