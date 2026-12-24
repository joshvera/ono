import { unitsOf } from "#otp/units";
import { completed, World } from "./world.ts";

const keyOf = value => JSON.stringify(value);
/** Values without doubles, in the order they came. */
const set = values => [...new Map(values.map(value => [keyOf(value), value])).values()];
const sameLines = (a, b) => a.length === b.length
  && new Set([...a, ...b].map(({ worker, n, kind, run, since }) => keyOf([worker, n, kind, run, since]))).size === a.length;

/**
 * onod and the agents belong to the driver: which wakes they have, which of those they took, and what they were told.
 * So does what the spec only has to state its properties. All else is read from ono-otp's state.
 */
export function wakes({ workers: count, events, named, blocks, vacancies, handovers, givingUp, splits, repeats, deletes }) {
  const w = new World();
  w.online();
  const project = w.project("p");
  const readers = { R1: w.open(project), R2: w.open(project) };
  w.promote(project, readers.R1);
  const names = Array.from({ length: count }, (_, at) => `w${at + 1}`);
  const own = names.slice(0, named);
  const ids = Object.fromEntries(names.map(name => [name, w.open(own.includes(name) ? null : project)]));
  for (const name of own) w.command({ name: "agents_supervise", args: { worker: ids[name], supervisor: readers.R1 } });
  const readerOf = session => Object.keys(readers).find(name => readers[name] === session);
  const workerOf = session => names.find(name => ids[name] === session);

  let others = 0, requests = 0;
  /** Every signal by the ID of its event. */
  const lines = new Map();
  const counts = Object.fromEntries(names.map(name => [name, 0]));
  const since = Object.fromEntries(names.map(name => [name, 0]));
  /** The prompt that may have gone in, by worker. */
  const prompts = new Map();
  const open = { R1: null, R2: null };
  /** Attempts that onod has given up on, and whose prompt has not come. */
  const lost = [];
  /** What the text of a wake said under each event that it names. */
  const told = new Map();
  let known = [], heard = [], twice = [], owed = [];

  const number = id => Number(id.split("/")[1]);
  const isNamed = line => own.includes(line.worker);
  /** All that a unit stands for. Of repeated failures it only names the first and the last. */
  const standsFor = ({ worker, kind, events }) => {
    if (kind !== "failed" || events.length < 2) return events;
    const [first, last] = [number(events[0]), number(events.at(-1))];
    return [...lines.keys()].filter(id => lines.get(id).worker === workerOf(worker) && lines.get(id).kind === "Fail"
      && number(id) >= first && number(id) <= last);
  };
  const units = () => w.state.mailbox.flatMap(unitsOf);
  const waitingIds = () => new Set(units().flatMap(standsFor));
  const waiting = () => [...waitingIds()].map(id => lines.get(id));
  const saidBy = events => set(events.flatMap(id => told.get(id) ?? [id])).map(id => lines.get(id));
  const stillWaiting = found => {
    const now = new Set(waiting());
    return found.filter(line => now.has(line));
  };
  const holder = () => {
    const now = w.state.projects.get(project).orchestrator;
    return typeof now === "object" ? readerOf(now.session) : undefined;
  };
  const isFor = (line, reader) => isNamed(line) ? reader === "R1" : holder() === reader;
  const again = () => set(w.state.past.flatMap(({ session, again: events }) =>
    stillWaiting(saidBy(events)).map(line => ({ reader: readerOf(session), line }))));
  const undecided = () => w.state.unresolved.map(({ key, mail }) =>
    ({ key, reader: readerOf(key.session), lines: stillWaiting(saidBy(mail.source.events)) })).filter(({ lines: found }) => found.length);
  const past = () => w.state.past.flatMap(({ message, session, events, taken }) => {
    const reader = readerOf(session);
    const found = stillWaiting(saidBy(events));
    if (!found.length) return [];
    // onod can have given up on one attempt at a message that a later attempt delivered.
    const isLost = lost.some(({ key }) => key.message === message && key.session === session);
    return [...(taken ? [{ reader, lines: found, taken: true }] : []), ...(isLost ? [{ reader, lines: found, taken: false }] : [])];
  });
  const blocked = name => (w.state.sessions.get(ids[name])?.blocks.size ?? 0) > 0;
  const isOver = name => Boolean(w.state.sessions.get(ids[name])?.ended);
  const isArchived = name => w.state.sessions.get(ids[name])?.archived !== false;
  const canSignal = name => !blocked(name) && !isOver(name) && counts[name] < events;

  const hears = (name, event, id = `other${others++}`) => {
    w.hears(ids[name], id, event);
    return id;
  };
  const signals = (name, kind, event) => {
    const n = ++counts[name];
    const id = `${name}/${n}/${kind}`;
    const line = { worker: name, n, kind, run: n, since: n };
    if (kind === "Fail" && repeats) line.since = since[name] && !prompts.has(name) ? since[name] : n;
    lines.set(id, line);
    hears(name, event, id);
    const mail = w.state.mailbox.find(({ source }) => source.type === "signal"
      && (source.eventId === id || source.lines?.some(({ eventId }) => eventId === id)));
    if (kind === "Fail" && repeats) line.run = number(mail?.source.run?.id ?? id);
    owed.push(line);
  };
  /** A turn, which has taken the prompt if one went in. Nobody links it. */
  const turn = (name, kind, outcome) => {
    const prompt = prompts.get(name);
    if (prompt) w.must({ type: "reply", key: prompt, result: { type: "delivered" } });
    const id = hears(name, { type: "working" });
    signals(name, kind, { ...completed(id), outcome });
    prompts.delete(name);
    if (repeats) since[name] = kind === "Fail" ? lines.get(`${name}/${counts[name]}/Fail`).since : 0;
  };

  /** What this session is sent now that its tab is ready, or null if that is nothing. Then its tab was not. */
  const ready = reader => {
    const before = w.state;
    w.hears(readers[reader], `other${others++}`, { type: "ready" });
    const [sent] = w.effects.flatMap(effect => effect.type === "deliver" && effect.delivery.session === readers[reader] ? [effect.delivery] : []);
    if (!sent) {
      w.state = before;
      return null;
    }
    const { message, session, attempt } = sent;
    const key = { message, session, attempt };
    const pending = w.state.inFlight.find(other => other.key.attempt === attempt);
    for (const unit of units()) {
      if (unit.events.some(id => pending.mail.source.events.includes(id))) for (const id of unit.events) told.set(id, standsFor(unit));
    }
    open[reader] = { key, lines: saidBy(pending.mail.source.events), taken: false };
    return open[reader];
  };
  const learns = (reader, found) => {
    known = set([...known, ...stillWaiting(found).map(line => ({ reader, line }))]);
  };
  /** The one that a person decides about. */
  const asked = ({ reader, lines: wanted }) => undecided().find(other => other.reader === reader && sameLines(other.lines, wanted));
  const forgetTwice = ({ reader, lines: found }) => {
    twice = twice.filter(({ reader: other, line }) => other !== reader || !found.includes(line));
  };

  const steps = {
    completes(name) {
      if (!canSignal(name)) return false;
      turn(name, "Plain", "completed");
    },
    fails(name) {
      if (!canSignal(name)) return false;
      // Where the spec has no runs, no failure is like the one before.
      const before = [...lines.values()].filter(({ worker, kind }) => worker === name && kind === "Fail").length;
      turn(name, "Fail", repeats || before % 2 ? "errored" : "interrupted");
    },
    prompt_goes(name) {
      if (!repeats || !canSignal(name) || prompts.has(name)) return false;
      hears(name, { type: "ready" });
      if (!w.effects.some(({ type }) => type === "deliver")) {
        w.command({ name: "agents_prompt", args: { agentId: ids[name], requestId: String(++requests), text: "go" } });
      }
      const [{ delivery: { message, session, attempt } }] = w.effects.filter(({ type }) => type === "deliver");
      prompts.set(name, { message, session, attempt });
    },
    prompt_is_refused(name) {
      if (!prompts.has(name)) return false;
      w.must({ type: "reply", key: prompts.get(name), result: { type: "busy", state: "working" } });
      prompts.delete(name);
    },
    blocks(name) {
      if (!blocks || !canSignal(name)) return false;
      signals(name, "Block", { type: "blocked", record: null, on: "permission" });
    },
    person_answers(name) {
      if (!blocked(name)) return false;
      hears(name, { type: "unblocked", record: null });
    },
    delete_is_asked(name) {
      if (!deletes || isArchived(name)) return false;
      w.command({ name: "agents_delete", args: { agentId: ids[name], mode: "archive" } });
    },
    delete_fails(name) {
      if (!isArchived(name) || isOver(name)) return false;
      const [request] = [...w.state.pendingHostCommands].find(([, { command }]) => command.name === "agents_delete");
      w.must({ type: "host_result", request, session: ids[name], result: { type: "failed", code: "busy", message: "busy" } });
    },
    deleted_worker_ends(name) {
      if (!isArchived(name) || isOver(name)) return false;
      hears(name, { type: "ended", reason: "normal", stranded: false, evidence: null });
    },
    window_ends({ reader, worker, run }) {
      const found = [...w.state.windows].find(([, window]) =>
        window.reader === readers[reader] && window.worker === ids[worker] && number(window.run) === run);
      if (!found) return false;
      w.state = { ...w.state, windows: new Map(w.state.windows).set(found[0], { ...found[1], until: 0 }) };
      w.must({ type: "alarm" });
      // An alarm repeats what has no final answer. onod refuses a refused prompt again.
      for (const { type, delivery } of w.effects) {
        if (type !== "deliver" || !workerOf(delivery.session) || prompts.has(workerOf(delivery.session))) continue;
        const { message, session, attempt } = delivery;
        w.must({ type: "reply", key: { message, session, attempt }, result: { type: "busy", state: "working" } });
      }
    },
    wake_opens(reader, isCut) {
      return !open[reader] && (splits || !isCut) && ready(reader) !== null;
    },
    agent_takes(reader) {
      if (!open[reader] || open[reader].taken) return false;
      // The first answer is lost, so it is asked again. That must be the same wake with the same text.
      if (stillWaiting(open[reader].lines).some(line => isFor(line, reader))) ready(reader);
      learns(reader, open[reader].lines);
      open[reader] = { ...open[reader], taken: true };
    },
    answer_arrives(reader) {
      if (!open[reader]?.taken) return false;
      const { key } = open[reader];
      open[reader] = null;
      w.must({ type: "reply", key, result: { type: "delivered" } });
      return reader;
    },
    gives_up(reader) {
      if (!givingUp || !open[reader]) return false;
      const { key, lines: found } = open[reader];
      const mine = stillWaiting(found).filter(line => isFor(line, reader));
      twice = set([...twice, ...again().filter(({ reader: other, line }) => other === reader && mine.includes(line))]);
      lost.push({ key, reader });
      open[reader] = null;
      w.must({ type: "unresolved", key });
    },
    late_prompt({ reader, lines: wanted, taken }) {
      if (taken || !wanted.length) return false;
      const found = lost.filter(({ key }) => key.session === readers[reader] && w.state.past.some(({ message, session, events }) =>
        message === key.message && session === key.session && sameLines(stillWaiting(saidBy(events)), wanted)));
      if (!found.length) return false;
      learns(reader, wanted.map(({ worker, n, kind }) => lines.get(`${worker}/${n}/${kind}`)));
      for (const entry of found) {
        lost.splice(lost.indexOf(entry), 1);
        w.must({ type: "taken", key: entry.key });
      }
      return reader;
    },
    person_says_read(wake) {
      const entry = asked(wake);
      if (!entry || !entry.lines.every(line => known.some(other => other.reader === entry.reader && other.line === line))) return false;
      w.must({ type: "settle", settle: { ...entry.key, action: "read" } });
      return entry.reader;
    },
    person_resends(wake) {
      const entry = asked(wake);
      if (!entry || open[entry.reader]) return false;
      const { text } = w.state.unresolved.find(({ key }) => key.attempt === entry.key.attempt).mail;
      w.must({ type: "settle", settle: { ...entry.key, action: "resend" } });
      const sent = ready(entry.reader);
      if (sent?.key.message !== entry.key.message || sent.key.attempt === entry.key.attempt) throw new Error("not the same wake as a new attempt");
      if (w.effects.find(({ type }) => type === "deliver").delivery.text !== text) throw new Error("not the same text");
      open[entry.reader] = { ...sent, lines: entry.lines };
      forgetTwice(entry);
    },
    person_releases(wake) {
      const entry = asked(wake);
      if (!entry) return false;
      w.must({ type: "settle", settle: { ...entry.key, action: "release" } });
      forgetTwice(entry);
    },
    role_moves(to) {
      const reader = to === "None" ? undefined : to.Some;
      if (!handovers || reader === holder() || (!reader && !vacancies)) return false;
      for (const entry of undecided()) forgetTwice({ ...entry, lines: entry.lines.filter(line => !isNamed(line)) });
      if (reader) w.promote(project, readers[reader]);
      else w.command({ name: "projects_move", args: { sessions: [readers[holder()]], projectId: null } });
      return reader;
    },
  };

  return {
    step(action, args) {
      const before = waiting();
      // Only a broken ono-otp gives a second text to an attempt.
      const reader = action === "asks_again" ? false : steps[action](...args);
      if (reader === false) return false;
      const now = new Set(waiting());
      const gone = before.filter(line => !now.has(line));
      if (repeats && typeof reader === "string") {
        heard = set([...heard, ...gone.filter(({ kind }) => kind === "Fail")
          .map(({ worker, since: first }) => ({ reader, worker, since: first }))]);
      }
      owed = owed.filter(line => !gone.includes(line));
      known = known.filter(({ line }) => now.has(line));
      twice = twice.filter(({ line }) => now.has(line));
      return true;
    },
    snapshot: () => ({
      count: names.map(name => [name, counts[name]]),
      blocked: names.filter(blocked),
      run: names.map(name => [name, repeats && w.state.runs.has(ids[name]) ? number(w.state.runs.get(ids[name]).id) : 0]),
      since: names.map(name => [name, since[name]]),
      prompted: [...prompts.keys()],
      doubt: set([...w.state.doubts.values()].map(({ session }) => workerOf(session))),
      archived: names.filter(isArchived),
      ended: names.filter(isOver),
      named: own,
      holder: holder() ? { Some: holder() } : "None",
      waiting: waiting(),
      open: Object.entries(open).map(([reader, wake]) =>
        [reader, wake ? { Some: { lines: wake.lines, taken: wake.taken } } : "None"]),
      past: set(past()),
      again: again(),
      twice,
      unresolved: set(undecided().map(({ reader, lines: found }) => ({ reader, lines: found }))),
      windows: repeats ? [...w.state.windows.values()].map(({ reader, worker, run }) => ({
        reader: readerOf(reader), worker: workerOf(worker), run: number(run), since: lines.get(run).since })) : [],
      owed, known, heard, untold: false,
    }),
  };
}
