// ono-otp's State in the Durable Object's SQLite database, one row per entry of each collection.
// A value is limited to 2 MB, and seenEvents and submissions only grow, so one row for all would fail in the end.
import type { DurableObjectStorage } from "@cloudflare/workers-types";
import type { Session, State } from "ono-otp/contract";
import { empty } from "ono-otp/transition";
import { upgrade } from "ono-otp/upgrade";
import type { Stored as StoredState } from "ono-otp/upgrade";

// ─── Values ──────────────────────────────────────────────────────────────────

type Tagged = { $: "map" | "set"; of: unknown[] };

const isTagged = (value: unknown): value is Tagged =>
  typeof value === "object" && value !== null && "$" in value && "of" in value && Array.isArray(value.of);

/** JSON with Map and Set at any depth. State's plain objects have fixed field names, so none is called "$". */
export function encode(value: unknown): string {
  return JSON.stringify(value, (_name, part: unknown) => {
    if (part instanceof Map) return { $: "map", of: [...part] } satisfies Tagged;
    if (part instanceof Set) return { $: "set", of: [...part] } satisfies Tagged;
    return part;
  });
}

export function decode(text: string): unknown {
  return JSON.parse(text, (_name, part: unknown) => {
    if (!isTagged(part)) return part;
    return part.$ === "set" ? new Set(part.of) : new Map(part.of.filter(isPair));
  });
}

const isPair = (value: unknown): value is [unknown, unknown] => Array.isArray(value) && value.length === 2;

// ─── Rows ────────────────────────────────────────────────────────────────────

type Rows = ReadonlyMap<string, unknown>;

/** Every field of State as ordered rows. A list's key is its index, a single value's is empty. */
function rowsOf(field: unknown): Rows {
  if (field instanceof Map) return field;
  if (field instanceof Set) return new Map([...field].map(entry => [String(entry), true]));
  if (Array.isArray(field)) return new Map(field.map((entry, index) => [String(index), entry]));
  return new Map([["", field]]);
}

/** The opposite of rowsOf. The field's initial value says what kind it is. */
function fieldOf(initial: unknown, rows: Rows): unknown {
  if (initial instanceof Map) return rows;
  if (initial instanceof Set) return new Set(rows.keys());
  if (Array.isArray(initial)) return [...rows.values()];
  return rows.has("") ? rows.get("") : initial;
}

/** Rows keep the place they were first written to. True if that still gives the order of next. */
function keepsOrder(before: Rows, next: Rows): boolean {
  const order = next.keys();
  for (const key of before.keys()) {
    if (next.has(key) && order.next().value !== key) return false;
  }
  return true;
}

type Later = "requested" | "renamesTaken" | "adoption";
type Stored = Omit<Session, Later> & Partial<Pick<Session, Later>>;

/**
 * A session can be from before these were stored. Nobody knows what it was opened with, no rename was taken, and ono
 * opened it itself.
 */
const current = (session: Stored): Session => ({
  ...session, requested: session.requested ?? { model: null, effort: null }, renamesTaken: session.renamesTaken ?? 0,
  adoption: session.adoption ?? null,
});

// ─── The database ────────────────────────────────────────────────────────────

const ALARM = "alarm";

export class Store {
  readonly #storage: DurableObjectStorage;
  #alarm: number | null;

  constructor(storage: DurableObjectStorage) {
    this.#storage = storage;
    storage.sql.exec(`
      CREATE TABLE IF NOT EXISTS entries (
        position INTEGER PRIMARY KEY, field TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, UNIQUE (field, key)
      );
      CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      -- The old rows that the rename to orchestrator kept. Remove this line once every account has started with it.
      DROP TABLE IF EXISTS entries_before_rename;
    `);
    const [alarm] = storage.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = ?", ALARM).toArray();
    this.#alarm = alarm ? Number(alarm.value) : null;
  }

  load(): State {
    const found = new Map<string, Map<string, unknown>>();
    const rows = this.#storage.sql.exec<{ field: string; key: string; value: string }>(
      "SELECT field, key, value FROM entries ORDER BY position");
    for (const { field, key, value } of rows) {
      const entries = found.get(field) ?? new Map<string, unknown>();
      found.set(field, entries.set(key, decode(value)));
    }
    // Only commit writes these rows, from a State. A field added to State later starts at its initial value.
    const state = Object.fromEntries(Object.entries(empty).map(([field, initial]) =>
      [field, fieldOf(initial, found.get(field) ?? new Map())])) as StoredState;
    const stored = { ...state, sessions: new Map([...state.sessions].map(([id, session]) => [id, current(session)])) };
    const next = upgrade(stored);
    // commit only writes what differs from the state before, so the rows have to be the ones that this returns.
    if (next !== stored) this.#storage.transactionSync(() => this.#write(stored, next));
    return next;
  }

  /**
   * All of it or nothing, the alarm included. ono-otp replaces what it changes and keeps the rest, so
   * comparing references finds the rows to write. An alarm input has used up the alarm that was set.
   */
  commit(before: State, next: State, alarm: { fired: boolean; asked: readonly number[] }): void {
    const due = Math.min(...alarm.asked, alarm.fired ? Infinity : this.#alarm ?? Infinity);
    const at = due === Infinity ? null : due;
    const now = Date.now();
    // The runtime gives up on an alarm that fails too often, and tells nobody. One that is overdue may be gone.
    const isOverdue = at !== null && at <= now;
    this.#storage.transactionSync(() => {
      this.#write(before, next);
      if (at === this.#alarm && !alarm.fired && !isOverdue) return;
      this.#storage.sql.exec("DELETE FROM meta WHERE key = ?", ALARM);
      if (at === null) return;
      this.#storage.sql.exec("INSERT INTO meta (key, value) VALUES (?, ?)", ALARM, String(at));
      void this.#storage.setAlarm(Math.max(at, now));
    });
    this.#alarm = at;
  }

  /** Within a transaction, so that all of it is written or nothing. */
  #write(before: StoredState, next: State): void {
    const old = new Map<string, unknown>(Object.entries(before));
    for (const [field, value] of Object.entries(next)) {
      if (value !== old.get(field)) this.#writeField(field, rowsOf(old.get(field)), rowsOf(value));
    }
  }

  #writeField(field: string, before: Rows, next: Rows): void {
    const { sql } = this.#storage;
    let known = before;
    if (!keepsOrder(before, next)) {
      sql.exec("DELETE FROM entries WHERE field = ?", field);
      known = new Map();
    }
    for (const key of known.keys()) {
      if (!next.has(key)) sql.exec("DELETE FROM entries WHERE field = ? AND key = ?", field, key);
    }
    for (const [key, value] of next) {
      if (known.has(key) && known.get(key) === value) continue;
      sql.exec(
        "INSERT INTO entries (field, key, value) VALUES (?, ?, ?) ON CONFLICT (field, key) DO UPDATE SET value = excluded.value",
        field, key, encode(value));
    }
  }
}
