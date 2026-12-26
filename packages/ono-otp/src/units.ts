import type { SignalLine, State } from "./contract";
import { recipient, type Draft, type Queued } from "#otp/draft";
import { repeated } from "#otp/signals";
import { unread } from "#otp/waiting";

type Reported = Extract<Queued["source"], { type: "signal" }>;
export type Kind = Reported["kind"];
type Outcomes = Extract<Reported, { kind: "completed" | "failed" }>;

/** Only outcomes have lines, and are put together. A block or a silence is taken back once it is over. */
export const isOutcome = (source: Queued["source"]): source is Outcomes =>
  source.type === "signal" && (source.kind === "completed" || source.kind === "failed");

/** What is told as a whole: a block, a silence, one outcome, or repeated failures. A message can have several completions. */
export type Unit = {
  mail: Queued;
  worker: string;
  kind: Kind;
  events: readonly string[];
  detail: string;
  /** The turn of a completion that a receipt covers too, or null. */
  plainTurn: string | null;
};

/** A signal from before there were lines has its words only in the text. */
const wordsOf = ({ text }: Queued) => text.split("\n").slice(1).join(" ");

export function unitsOf(mail: Queued): readonly Unit[] {
  const { source } = mail;
  if (source.type !== "signal") return [];
  const { worker, kind } = source;
  if (!isOutcome(source) || !source.lines?.length) {
    return [{ mail, worker, kind, events: [source.eventId], detail: wordsOf(mail), plainTurn: null }];
  }
  const { lines, run } = source;
  if (run && run.repeats > 1) {
    return [{ mail, worker, kind, events: lines.map(({ eventId }) => eventId), detail: repeated(run), plainTurn: null }];
  }
  return lines.map(({ eventId, detail, plainTurn }) => ({ mail, worker, kind, events: [eventId], detail, plainTurn }));
}

/** Keep the first line, even if the worker was renamed or erased. Text stored in the old format loses its last line here. */
export function withLines(mail: Queued, lines: readonly SignalLine[]): Queued {
  const { source } = mail;
  const first = lines[0];
  if (!first || !isOutcome(source)) return mail;
  const details = source.run && source.run.repeats > 1 ? [repeated(source.run)] : lines.map(({ detail }) => detail);
  const text = [mail.text.split("\n", 1)[0], ...details].join("\n");
  return { ...mail, text, source: { ...source, eventId: first.eventId, lines } };
}

/** Take these out of the mailbox. A message goes with its last one. */
export function strike(draft: Draft, isGone: (unit: Unit) => boolean): void {
  let hasChanged = false;
  const mailbox = draft.next.mailbox.flatMap(mail => {
    const units = unitsOf(mail);
    const gone = new Set(units.filter(isGone).flatMap(({ events }) => events));
    if (!gone.size) return [mail];
    hasChanged = true;
    const { source } = mail;
    if (!isOutcome(source) || units.every(({ events }) => events.every(id => gone.has(id)))) return [];
    return [withLines(mail, (source.lines ?? []).filter(({ eventId }) => !gone.has(eventId)))];
  });
  if (hasChanged) draft.next.mailbox = mailbox;
}

/** Those of these events that still wait to be read, of a signal or of a prompt, with the session that is to read them now. */
export function waiting(state: State, events: readonly string[]): readonly { events: readonly string[]; reader: string | null }[] {
  const named = new Set(events);
  return [
    ...state.mailbox.flatMap(mail => unitsOf(mail)
      .filter(unit => unit.events.some(id => named.has(id)))
      .map(unit => ({ events: unit.events, reader: recipient(state, mail.target) }))),
    ...unread(state).filter(({ event }) => named.has(event)).map(({ event, reader }) => ({ events: [event], reader })),
  ];
}
