import { unitsOf } from "#otp/units";
import { World } from "./world.ts";

const some = value => value === null ? "None" : { Some: value };
const isSame = (a, b) => JSON.stringify(a) === JSON.stringify(b);
/** In seconds. Both are over soon, since nothing may compare them with the clock. */
const RESETS = { Sooner: 60, Later: 120 };
const KINDS = { usage_limit: "Usage", connection: "Connection", other: "Other" };

/** A cause of the spec as onod sends it, and back. */
const sentAs = cause => cause === "Connection" ? { type: "connection" } : cause === "Other" ? { type: "other" }
  : { type: "usage_limit", ...(cause.Usage !== "Unnamed" && { resets_at: RESETS[cause.Usage] }) };
const readAs = ({ type, resets_at: at }) => type !== "usage_limit" ? KINDS[type]
  : { Usage: Object.keys(RESETS).find(name => RESETS[name] === at) ?? "Unnamed" };

/** Of several usage limits the latest time counts. Worked out here and not with ono-otp's own function, or that would be compared with itself. */
function expectedOf(causes) {
  const times = causes.flatMap(cause => typeof cause === "object" ? [cause.Usage] : []);
  const latest = ["Later", "Sooner", "Unnamed"].find(time => times.includes(time));
  return [...new Set(causes.filter(cause => typeof cause === "string")), ...(latest ? [{ Usage: latest }] : [])];
}

/**
 * The harness and onod belong to the driver: turns, evidence, what is noted, and whether a question is open. The rest is
 * read from ono-otp's state. Fields that only state the spec's properties are left to it.
 */
export function failureCauses({ turns, handovers, times }) {
  const w = new World();
  w.online();
  const project = w.project("p");
  const readers = { R1: w.open(project), R2: w.open(project) };
  const worker = w.open(project);
  w.promote(project, readers.R1);
  // The spec has no completions. In a run a turn that completes only ends it.
  w.state = { ...w.state, supervisions: new Map([...w.state.supervisions].map(([id, supervision]) =>
    [id, supervision.worker === worker ? { ...supervision, on: ["failed"] } : supervision])) };

  let turn = 0, phase = "Idle", isPrompted = false, note = null, isOpen = false, isLimited = false, others = 0, requests = 0;
  let evidence = [], open = null;
  const fired = new Set();
  /** What ono-otp was told of each failure by the time that it stored it, or while nobody had been shown it. */
  const causes = new Map();
  /** The run that this reader was told of last. */
  const told = { R1: null, R2: null };

  const number = id => Number(id.split("/")[1]);
  const holder = () => {
    const { session } = w.state.projects.get(project).orchestrator;
    return Object.keys(readers).find(name => readers[name] === session);
  };
  const hears = (session, event, id = `other/${others++}`) => {
    w.hears(session, id, event);
    return id;
  };

  /** Of repeated failures a unit only names the first and the last, and has one cause of each kind. */
  const linesOf = ({ events, mail: { source: { run } } }) => {
    const [first, last] = [events[0], events.at(-1)];
    const since = number(run.id);
    const known = (run.causes ?? []).map(readAs);
    if (first === last) {
      return [{ id: { turn: number(first), is_late: first.startsWith("late/") }, since, cause: some(known[0] ?? null) }];
    }
    const all = Array.from({ length: number(last) - number(first) + 1 }, (_, at) => number(first) + at);
    const expected = expectedOf(all.flatMap(at => causes.get(at) ?? []));
    const isRight = expected.length === known.length && expected.every(cause => known.some(other => isSame(other, cause)));
    // A cause that got lost shows as the others being told of every turn.
    return all.map(at => ({ id: { turn: at, is_late: false }, since, cause: some((isRight ? causes.get(at) : known[0]) ?? null) }));
  };
  const units = () => w.state.mailbox.flatMap(unitsOf);
  const waiting = () => units().flatMap(linesOf);
  const windows = reader => [...w.state.windows].filter(([, window]) => window.reader === readers[reader]);
  const endWindows = found => {
    if (!found.length) return;
    w.state = { ...w.state, windows: new Map([...w.state.windows].map(([key, window]) =>
      [key, found.some(([other]) => other === key) ? { ...window, until: 0 } : window])) };
    w.must({ type: "alarm" });
  };

  const explains = (cause, of) => {
    const id = `f/${of}`;
    const isShown = open?.lines.some(line => line.id.turn === of && !line.id.is_late);
    const waits = units().some(({ events }) => events.includes(id));
    // Another turn's, or a second one for the same. onod keeps both back, and ono-otp has to ignore them all the same.
    const isMeant = of === turn && phase === "Idle" && isOpen;
    if (isMeant && waits && !isShown) causes.set(of, cause);
    if (isMeant) {
      isOpen = false;
      isLimited ||= typeof cause === "object" && cause.Usage !== "Unnamed";
    }
    hears(worker, { type: "failure_explained", turn: `t/${of}`, cause: sentAs(cause) }, `late/${of}/${others++}`);
  };

  const steps = {
    turn_starts(prompted) {
      if (phase !== "Idle" || turn >= turns) return false;
      if (prompted) {
        w.command({ name: "agents_prompt", args: { agentId: worker, requestId: String(++requests), text: "go" } });
        hears(worker, { type: "ready" });
        const [{ delivery: { message, session, attempt } }] = w.effects.filter(({ type }) => type === "deliver");
        w.must({ type: "reply", key: { message, session, attempt }, result: { type: "delivered" } });
      }
      turn += 1;
      [phase, isPrompted, note, isOpen] = ["Working", prompted, null, false];
      hears(worker, { type: "working" }, `t/${turn}`);
    },
    turn_completes() {
      if (phase !== "Working") return false;
      [phase, note] = ["Idle", null];
      hears(worker, { type: "turn_ended", turn: `t/${turn}`, outcome: "completed", subagents: 0, asked: false });
    },
    turn_fails(cause, leaves) {
      if (phase !== "Working" || (typeof cause === "object" && (cause.Usage !== "Unnamed") !== times)) return false;
      phase = "Failing";
      if (leaves) evidence = [...evidence, { turn, cause }];
    },
    status_fires() {
      if (phase !== "Failing") return false;
      if (note !== null) causes.set(turn, note);
      isLimited ||= note !== null && typeof note === "object" && note.Usage !== "Unnamed";
      fired.add(turn);
      const cause = note === null ? {} : { cause: sentAs(note) };
      hears(worker, { type: "turn_ended", turn: `t/${turn}`, outcome: "errored", subagents: 0, asked: false, ...cause }, `f/${turn}`);
      [phase, isOpen, note] = ["Idle", note === null, null];
    },
    evidence_arrives(found, again) {
      const isThis = ({ turn: of, cause }) => of === found.turn && isSame(cause, found.cause);
      if (!evidence.some(isThis)) return false;
      if (!again) evidence = evidence.filter(other => !isThis(other));
      if (found.turn === turn && phase !== "Idle") note = found.cause;
      else if (fired.has(found.turn)) explains(found.cause, found.turn);
    },
    wake_opens() {
      if (open) return false;
      const before = w.state;
      const lines = waiting();
      hears(readers[holder()], { type: "ready" });
      const [sent] = w.effects.flatMap(effect => effect.type === "deliver" ? [effect.delivery] : []);
      if (!sent) {
        w.state = before;
        return false;
      }
      const { message, session, attempt } = sent;
      const { events } = w.state.inFlight.find(({ key }) => key.attempt === attempt).mail.source;
      const typed = units().filter(unit => unit.events.some(id => events.includes(id))).map(linesOf);
      const shown = typed.flat();
      // The runs with a folded signal that stands for failures with and without a cause.
      const mixed = typed.filter(own => own.some(({ cause }) => cause === "None") && own.some(({ cause }) => cause !== "None"))
        .map(([{ since }]) => since);
      open = {
        key: { message, session, attempt }, reader: holder(), mixed,
        lines: lines.filter(line => shown.some(other => isSame(line, other))),
      };
    },
    wake_is_confirmed() {
      if (!open) return false;
      const { key, reader, lines, mixed } = open;
      open = null;
      w.must({ type: "reply", key, result: { type: "delivered" } });
      const since = Math.max(...lines.map(line => line.since));
      // A folded signal has the kinds that are known. For the spec it also says that another failure had none.
      told[reader] = { since, isMixed: mixed.includes(since) || (told[reader]?.since === since && told[reader].isMixed) };
      // The spec has one window for each reader, so another run ends the one before.
      endWindows(windows(reader).filter(([, window]) => number(window.run) !== since));
    },
    window_ends(reader) {
      if (!windows(reader).length) return false;
      told[reader] = null;
      endWindows(windows(reader));
    },
    role_moves() {
      if (!handovers || open) return false;
      w.promote(project, readers[holder() === "R1" ? "R2" : "R1"]);
    },
    limit_resets() {
      if (!isLimited) return false;
      isLimited = false;
      w.must({ type: "alarm" });
      // An alarm only repeats what has no answer yet.
      if (w.effects.some(({ type, delivery }) => type === "deliver" && delivery.attempt !== open?.key.attempt)) {
        throw new Error("a reset sends something");
      }
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot: () => ({
      turn, phase, is_prompted: isPrompted, under_way: evidence, note: some(note), is_open_question: isOpen,
      run: some(w.state.runs.has(worker) ? number(w.state.runs.get(worker).id) : null),
      waiting: waiting(),
      holder: holder(),
      open: some(open && { reader: open.reader, lines: open.lines }),
      past: "None",
      // ono-otp only remembers kinds, and the spec has the times too.
      ...(!times && { windows: Object.keys(readers).map(reader => {
        const [found] = windows(reader);
        if (!found) return [reader, "None"];
        const [, { run, told: kinds }] = found;
        const all = new Set([...kinds, ...(told[reader]?.isMixed ? ["other"] : [])]);
        return [reader, { Some: { since: number(run), told: [...all].map(type => readAs({ type })) } }];
      }) }),
      is_limited: isLimited,
    }),
  };
}
