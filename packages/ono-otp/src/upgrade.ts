import type { Mail, State } from "./contract";
import { unitsOf } from "#otp/units";

type Pending = State["inFlight"][number];
type Old = Omit<Pending, "mail"> & { mail: Mail | Pending["mail"] };
type Queued = State["mailbox"][number];
/** What can be stored. Before there were wakes, a signal was typed as it was, and left the mailbox for a person's decision. */
export type Stored = Omit<State, "inFlight" | "unresolved"> & { inFlight: readonly Old[]; unresolved: readonly Old[] };

const queuedOf = ({ mail }: Old): Queued | null => {
  const { source, seen: _seen, ...rest } = mail;
  return source.type === "signal" ? { ...rest, source, delivery: mail.delivery === "turn" ? "followUp" : mail.delivery } : null;
};

/** An attempt at a signal becomes a wake with that signal, under the ID and text that onod knows. */
function asWake(old: Old): Pending {
  const { mail } = old;
  const { source } = mail;
  if (source.type !== "signal") return { ...old, mail: { ...mail, source } };
  const queued = queuedOf(old);
  return { ...old, mail: {
    ...mail, target: { session: old.key.session },
    source: { type: "wake", events: queued ? unitsOf(queued).flatMap(({ events }) => events) : [], workers: [source.worker] },
  } };
}

const isOld = ({ mail }: Old) => mail.source.type === "signal";
const isCurrent = (state: Stored): state is State => ![...state.inFlight, ...state.unresolved].some(isOld);

function isStanding({ sessions }: Stored, { source }: Queued): boolean {
  return source.type !== "signal" || source.kind !== "blocked"
    || sessions.get(source.worker)?.blocks.get(source.record)?.eventId === source.eventId;
}

/** The same object if there is nothing to do. */
export function upgrade(state: Stored): State {
  if (isCurrent(state)) return state;
  const undecided = state.unresolved.filter(isOld);
  // A block that is over is not told any more, but the person's answer still frees the tab.
  const back = undecided.flatMap(old => queuedOf(old) ?? []).filter(mail => isStanding(state, mail));
  const place = (mailbox: readonly Queued[], mail: Queued) => {
    const later = mailbox.findIndex(other => other.delivery !== "interrupt" && other.createdAt > mail.createdAt);
    return later < 0 ? [...mailbox, mail] : [...mailbox.slice(0, later), mail, ...mailbox.slice(later)];
  };
  const unresolved = state.unresolved.map(asWake);
  return {
    ...state, inFlight: state.inFlight.map(asWake), unresolved, mailbox: back.reduce(place, state.mailbox),
    past: [...state.past, ...undecided.map(asWake).flatMap(({ key: { message, session }, mail: { source } }) =>
      source.type === "wake" ? [{ message, session, events: source.events, again: source.events, taken: false }] : [])],
  };
}
