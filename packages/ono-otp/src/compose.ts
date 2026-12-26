// The text of a wake: who gets a place in it, and what is left for the next one.
import { clip } from "#otp/signals";
import type { Unit } from "#otp/units";

const WORKERS = 8;
/** In characters. A first worker with much to tell can take more. */
const ROOM = 1_500;
const REASON = 200;

// The most urgent first. A failure that is held is worth no wake, so its worker comes after all others.
const RANK: Record<Item["kind"], number> = { blocked: 0, failed: 1, stuck: 2, waiting: 3, silent: 4, completed: 5 };
const HELD = 6;

/**
 * A signal, or what is to be said of the prompts to one worker, which is stored nowhere. name is what the worker is called,
 * with the agentId that the agents_* tools take.
 */
export type Item = Omit<Unit, "mail" | "kind"> & {
  kind: Unit["kind"] | "waiting"; name: string; isHeld: boolean;
  /** Its words speak of prompts, and those can be over at any time. */
  isAboutPrompts?: true;
};
type Entry = { worker: string; items: readonly Item[]; rank: number };
export type Composed = { text: string; events: readonly string[]; workers: readonly string[] };

const rankOf = ({ kind, isHeld }: Item) => isHeld ? HELD : RANK[kind];
const urgency = (items: readonly Item[]) => items.reduce((rank, item) => Math.min(rank, rankOf(item)), HELD);

/**
 * What to tell next, or null if nothing is worth a wake. What is told again and what is new never share a wake, or a
 * person would have to decide about half of one. The more urgent goes first, and if they are alike, the older.
 */
export function compose(again: readonly Item[], fresh: readonly Item[]): Composed | null {
  const isAgain = urgency(again) < HELD && urgency(again) <= urgency(fresh);
  const [items, others] = isAgain ? [again, fresh] : [fresh, again];
  if (urgency(items) === HELD) return null;
  const entries = entriesOf(items);
  const shown = choose(entries, chosen => render(chosen, [...items, ...others], isAgain).length <= ROOM);
  return {
    text: render(shown, [...items, ...others], isAgain),
    events: shown.flatMap(entry => entry.items.flatMap(({ events }) => events)),
    workers: shown.map(({ worker }) => worker),
  };
}

/** One for each worker, by its most urgent signal and then by age. Each keeps its own order. */
function entriesOf(items: readonly Item[]): readonly Entry[] {
  const byWorker = new Map<string, Item[]>();
  for (const item of items) byWorker.set(item.worker, [...byWorker.get(item.worker) ?? [], item]);
  return [...byWorker].map(([worker, own]) => ({ worker, items: own, rank: urgency(own) })).sort((a, b) => a.rank - b.rank);
}

/** First each worker up to the signal that gave it its place. Then the rest, as far as there is room. */
function choose(entries: readonly Entry[], fits: (shown: readonly Entry[]) => boolean): readonly Entry[] {
  let shown: readonly Entry[] = [];
  for (const entry of entries.slice(0, WORKERS)) {
    const news = entry.items.findIndex(item => rankOf(item) === entry.rank);
    const next = [...shown, { ...entry, items: entry.items.slice(0, news + 1) }];
    // The first goes in anyway, so that there is always progress.
    if (shown.length > 0 && !fits(next)) break;
    shown = next;
  }
  for (const [at, { items }] of entries.slice(0, shown.length).entries()) {
    for (let count = (shown[at]?.items.length ?? 0) + 1; count <= items.length; count++) {
      const next = shown.map((entry, index) => index === at ? { ...entry, items: items.slice(0, count) } : entry);
      if (!fits(next)) break;
      shown = next;
    }
  }
  return shown;
}

// ─── Words ───────────────────────────────────────────────────────────────────

const plural = (count: number, one: string) => `${count} more ${one}${count === 1 ? "" : "s"}`;
const KINDS: readonly Item["kind"][] = ["blocked", "failed", "stuck", "waiting", "silent", "completed"];
const kindsOf = (items: readonly Item[]) => KINDS.filter(kind => items.some(item => item.kind === kind));

const words = ({ kind, detail }: Item) => kind === "blocked" ? clip(detail, REASON) : detail;

function render(shown: readonly Entry[], all: readonly Item[], isAgain: boolean): string {
  const kinds = `[Supervision: ${kindsOf(shown.flatMap(({ items }) => items)).join(", ")}]`;
  const again = isAgain ? " (again)" : "";
  const rest = remainder(shown, all);
  const [only, second] = shown;
  if (only && !second) {
    return [`${kinds} ${nameOf(only)}${again}`, ...only.items.map(words), ...rest].join("\n");
  }
  const lines = shown.map(entry =>
    `- ${kindsOf(entry.items)[0]} ${nameOf(entry)}: ${brief(entry.items).join("; ")}`);
  return [`${kinds} ${new Set(all.map(({ worker }) => worker)).size} agents${again}`, ...lines, ...rest].join("\n");
}

/** What is only counted stays in the mailbox. agents_list does not say how a turn ended. */
function remainder(shown: readonly Entry[], all: readonly Item[]): readonly string[] {
  const told = new Set(shown.flatMap(({ items }) => items.flatMap(({ events }) => events)));
  const here = new Set(shown.map(({ worker }) => worker));
  const left = all.filter(({ events }) => !events.every(id => told.has(id)));
  const elsewhere = entriesOf(left.filter(({ worker }) => !here.has(worker)));
  const signals = left.filter(({ worker }) => here.has(worker)).length;
  const counts = KINDS.map(kind => ({ kind, count: elsewhere.filter(({ items }) => kindsOf(items)[0] === kind).length }))
    .filter(({ count }) => count > 0).map(({ kind, count }) => `${count} ${kind}`);
  const parts = [
    ...(elsewhere.length ? [`${plural(elsewhere.length, "agent")} (${counts.join(", ")})`] : []),
    ...(signals ? [`${plural(signals, "signal")} of ${here.size === 1 ? "this agent" : "these agents"}`] : []),
  ];
  if (!parts.length) return [];
  return [`+${parts.join(" and ")} in the next wake.${elsewhere.length ? " agents_list shows who is idle or blocked now." : ""}`];
}

const nameOf = ({ worker, items }: Entry) => items.at(-1)?.name ?? worker;

/** Completions next to each other share their words. Every turn keeps its number. */
function brief(items: readonly Item[]): readonly string[] {
  const parts: { turns: string[]; requests: string[] | null; text: string }[] = [];
  for (const item of items) {
    const text = words(item);
    const [, turn, request] = item.plainTurn === null ? [] : /^turn (\S+) completed(?: for (.+))?$/s.exec(text) ?? [];
    const last = parts.at(-1);
    if (turn !== undefined && last?.turns.length && (last.requests !== null) === (request !== undefined)) {
      last.turns.push(turn);
      if (request !== undefined) last.requests?.push(request);
      continue;
    }
    parts.push({ turns: turn === undefined ? [] : [turn], requests: request === undefined ? null : [request], text });
  }
  return parts.map(({ turns, requests, text }) => turns.length < 2 ? text
    : `turns ${turns.join(", ")} completed${requests ? ` for ${requests.join(", ")}` : ""}`);
}
