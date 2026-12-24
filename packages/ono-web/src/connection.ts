// The one live connection to ono-worker. Every event is a whole View, so after a break the first one is the resync.
import type { View } from "ono-worker/view";
import { observe } from "#web/attention";
import type { Sightings } from "#web/attention";
import { moment } from "#web/clock";
import type { Moment } from "#web/clock";
import { Malformed } from "#web/parse";
import { isLocal, proofOf } from "#web/settings";
import type { Access } from "#web/settings";
import { EventParser } from "#web/sse";
import { parseView } from "#web/wire";

export type Refusal = "unauthorized" | "forbidden";
export type Problem =
  /** The browser does not say why: no network, a wrong address, or an origin that the worker does not allow. */
  | { type: "unreachable" }
  | { type: "http"; status: number }
  | { type: "not_a_stream" }
  | { type: "incompatible"; reason: string }
  | { type: "ended" }
  | { type: "silent" };

export type Link =
  | { type: "connecting"; problem: Problem | null }
  | { type: "live" }
  | { type: "waiting"; problem: Problem; retryAt: number }
  /** Trying again with the same token or session is no use. */
  | { type: "refused"; refusal: Refusal };

export type Snapshot = {
  link: Link;
  /** The newest one, also while the connection is down. */
  view: View | null;
  seen: Sightings;
  /** When the worker last said anything. Beyond this, the view may be out of date. */
  heardAt: Moment | null;
};

// A comment comes every 25 seconds.
export const SILENCE_MS = 60_000;
/** After a phone or laptop wakes up, one missed comment is enough to try again. */
const WAKE_SILENCE_MS = 30_000;
const FIRST_RETRY_MS = 1_000;
const LAST_RETRY_MS = 30_000;
const PROBE_MS = 10_000;

type End = { refusal: Refusal } | { problem: Problem };

export class Connection {
  readonly #credentials: Access;
  readonly #fetch: typeof fetch;
  readonly #listeners = new Set<() => void>();
  #snapshot: Snapshot = { link: { type: "connecting", problem: null }, view: null, seen: new Map(), heardAt: null };
  #running: AbortController | null = null;
  #attempt: { abort: AbortController; heardAt: Moment } | null = null;
  #skipWait: (() => void) | null = null;

  constructor(credentials: Access, request: typeof fetch = (...args) => fetch(...args)) {
    this.#credentials = credentials;
    this.#fetch = request;
  }

  readonly subscribe = (listener: () => void): (() => void) => {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  };
  readonly snapshot = (): Snapshot => this.#snapshot;

  start(): void {
    if (this.#running) return;
    this.#running = new AbortController();
    void this.#run(this.#running.signal);
  }

  stop(): void {
    this.#running?.abort();
    this.#running = null;
  }

  /** The page is visible or online again. Do not wait for a timer that may have slept as well. */
  wake(): void {
    this.#skipWait?.();
    if (!this.#attempt) return;
    const { abort, heardAt } = this.#attempt;
    // The time of day as well, since the other clock may have slept too. A wrong guess only reconnects.
    const now = moment();
    if (Math.max(now.wall - heardAt.wall, now.tick - heardAt.tick) > WAKE_SILENCE_MS) abort.abort();
  }

  #set(change: Partial<Snapshot>): void {
    this.#snapshot = { ...this.#snapshot, ...change };
    for (const listener of this.#listeners) listener();
  }

  async #run(stopped: AbortSignal): Promise<void> {
    let failures = 0;
    this.#set({ link: { type: "connecting", problem: null } });
    while (true) {
      const end = await this.#read(stopped);
      if (stopped.aborted) return;
      if ("refusal" in end) {
        this.#running = null;
        // Whoever holds a revoked token should not go on reading.
        this.#set({ link: { type: "refused", refusal: end.refusal }, view: null, seen: new Map(), heardAt: null });
        return;
      }
      failures = this.#snapshot.link.type === "live" ? 0 : failures + 1;
      const longest = Math.min(LAST_RETRY_MS, FIRST_RETRY_MS * 2 ** Math.min(failures, 10));
      // At random, so that every viewer does not come back at once after a deploy.
      const wait = longest / 2 + Math.random() * longest / 2;
      this.#set({ link: { type: "waiting", problem: end.problem, retryAt: Date.now() + wait } });
      await this.#wait(wait, stopped);
      if (stopped.aborted) return;
      this.#set({ link: { type: "connecting", problem: end.problem } });
    }
  }

  #wait(ms: number, stopped: AbortSignal): Promise<void> {
    return new Promise(resolve => {
      const done = () => {
        clearTimeout(timer);
        stopped.removeEventListener("abort", done);
        this.#skipWait = null;
        resolve();
      };
      const timer = setTimeout(done, ms);
      stopped.addEventListener("abort", done);
      this.#skipWait = done;
    });
  }

  /** One connection, from its start until it ends for whatever reason. */
  async #read(stopped: AbortSignal): Promise<End> {
    const abort = new AbortController();
    const attempt = { abort, heardAt: moment() };
    this.#attempt = attempt;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const heard = () => {
      attempt.heardAt = moment();
      clearTimeout(timer);
      timer = setTimeout(() => abort.abort(), SILENCE_MS);
    };
    heard();
    try {
      const response = await this.#fetch(`${this.#credentials.endpoint}/api/view/stream`, {
        ...proofOf(this.#credentials), signal: AbortSignal.any([stopped, abort.signal]),
        cache: "no-store", redirect: "error", referrerPolicy: "no-referrer",
      });
      if (response.status === 401) return { refusal: "unauthorized" };
      if (response.status === 403) return { refusal: "forbidden" };
      if (!response.ok) return { problem: { type: "http", status: response.status } };
      if (!response.body || !response.headers.get("content-type")?.startsWith("text/event-stream")) {
        return { problem: { type: "not_a_stream" } };
      }
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      const events = new EventParser();
      while (true) {
        const { value, done } = await reader.read();
        if (done) return { problem: { type: "ended" } };
        heard();
        const views = events.push(decoder.decode(value, { stream: true })).filter(({ event }) => event === "view");
        // Each one is complete, so only the last counts.
        const last = views.at(-1);
        if (last && !stopped.aborted) this.#show(parseView(JSON.parse(last.data), "view"));
      }
    } catch (error) {
      if (error instanceof Malformed) return { problem: { type: "incompatible", reason: error.message } };
      if (error instanceof SyntaxError) return { problem: { type: "incompatible", reason: "the event is not JSON" } };
      if (abort.signal.aborted) return { problem: { type: "silent" } };
      return await this.#hasSessionEnded(stopped) ? { refusal: "unauthorized" } : { problem: { type: "unreachable" } };
    } finally {
      clearTimeout(timer);
      // Also after an answer that was not read to its end.
      abort.abort();
      if (this.#attempt === attempt) this.#attempt = null;
      if (!stopped.aborted && this.#snapshot.link.type === "live") this.#set({ heardAt: attempt.heardAt });
    }
  }

  /**
   * Access refuses in the worker's place, without letting this origin read that, so it looks like no network. But this
   * page is behind Access as well, and may read what is said to itself. With this header that is a 401, not a login page.
   */
  async #hasSessionEnded(stopped: AbortSignal): Promise<boolean> {
    if (isLocal(this.#credentials) || this.#credentials.token !== null) return false;
    try {
      const { status, type } = await this.#fetch("/", {
        headers: { "x-requested-with": "XMLHttpRequest" }, signal: AbortSignal.any([stopped, AbortSignal.timeout(PROBE_MS)]),
        cache: "no-store", credentials: "same-origin", redirect: "manual",
      });
      return status === 401 || type === "opaqueredirect";
    } catch {
      return false;
    }
  }

  #show(view: View): void {
    const now = moment();
    this.#set({ link: { type: "live" }, view, seen: observe(this.#snapshot.seen, view, now), heardAt: now });
  }
}

/** The moment that the view stands for. It stops while the connection is down, so nothing turns stuck unseen. */
export const asOf = ({ link, heardAt }: Snapshot, now: Moment): Moment =>
  link.type === "live" || heardAt === null ? now : heardAt;
