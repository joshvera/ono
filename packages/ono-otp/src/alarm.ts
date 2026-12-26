// What has to happen without an input. The caller has one alarm for all of it.
import type { State } from "./contract";
import { DAY, type Draft } from "#otp/draft";
import { isCurrent } from "#otp/mailbox";
import * as silence from "#otp/silence";
import * as stuck from "#otp/stuck";
import * as timers from "#otp/timers";
import * as waiting from "#otp/waiting";

/** After an alarm none of these may still be at or before now, or it would come again at once, for ever. */
function deadline(state: State, now: number): number | null {
  const times = [
    ...state.inFlight.filter(pending => isCurrent(state, pending)).map(({ startedAt }) => startedAt + DAY),
    ...Array.from(state.records.values(), r => r.expiresAt),
    ...state.retained.map(({ expiresAt }) => expiresAt),
    ...Array.from(state.windows.values(), ({ until }) => until),
    ...Array.from(state.timers.values(), ({ dueAt }) => dueAt),
    ...Array.from(state.supervisions.values(), supervision => silence.dueAt(state, supervision)).filter(at => at !== null),
    ...stuck.deadlines(state),
    ...waiting.deadlines(state, now),
  ];
  return times.length ? times.reduce((a, b) => Math.min(a, b)) : null;
}

/** An alarm has come. dispatch looks after the attempts, the windows and the prompts that wait behind a turn. */
export function wake(draft: Draft): void {
  draft.next.records = new Map([...draft.next.records].filter(([, r]) => r.expiresAt > draft.now));
  draft.next.retained = draft.next.retained.filter(({ expiresAt }) => expiresAt > draft.now);
  silence.report(draft);
  stuck.wake(draft);
  timers.fire(draft);
  for (const { key } of draft.next.inFlight) draft.retries.add(key.session);
}

/** The caller keeps the earliest alarm asked for. Each alarm asks for the next one. */
export function schedule(draft: Draft, woken: boolean): void {
  const due = deadline(draft.next, draft.now);
  const isNews = woken || due !== deadline(draft.before, draft.now);
  const times = [isNews ? due : null, draft.wakeAt].filter(at => at !== null);
  if (times.length) draft.effects.push({ type: "alarm", at: Math.min(...times) });
}
