import { World } from "./world.ts";

const some = value => value === null ? "None" : { Some: value };
const isSame = (a, b) => JSON.stringify(a) === JSON.stringify(b);

/**
 * onod, the tabs and the runtime's alarm belong to the driver, with what Store.commit does about the alarm. All that it
 * reports of the rest is read from ono-otp's state. Fields that only state the spec's properties are left to the spec.
 */
export function roleTimer({ horizon, limit, sets: maxSets, hasWorker, hasSecond, hasNamed, hasTrouble, hasOther, givesUp, hasActivity, tickMinutes }) {
  const TICK = tickMinutes * 60_000;
  /** The spec ends before anything else is due: an attempt, for example, is kept for a day. */
  const FAR = 20 * TICK;
  /** Up, since an alarm must not come early. */
  const ticks = ms => Math.ceil(ms / TICK);
  const w = new World();
  w.tick = 0;
  w.online("h");
  // On a host of their own, which stays online.
  w.online("h2");
  const project = w.project("p");
  const ids = { First: w.open(project, "h2"), Second: w.open(project, "h2") };
  w.command({ name: "projects_update", args: { projectId: project, silentAfterMinutes: limit * TICK / 60_000 } });
  const silent = ["silent"];
  if (hasWorker) {
    w.command({ name: "agents_create", args: {
      idempotencyKey: "worker", harness: "claude", workspace: "file://h/w", projectId: project, superviseOn: silent,
    } });
    ids.Worker = w.response.session.id;
    for (const { request } of w.state.pendingHostCommands.values()) {
      w.must({ type: "host_result", request, session: ids.Worker, result: { type: "ok" } });
    }
  }
  /** Nobody is to hear of the other two. */
  const unwatch = () => {
    for (const worker of [ids.First, ids.Second]) w.command({ name: "agents_unsupervise", args: { worker } });
  };
  w.promote(project, ids.First);
  const superviseByName = () => w.command({ name: "agents_supervise", args: { worker: ids.Worker, supervisor: ids.First, on: silent } });
  if (hasNamed) superviseByName();
  unwatch();

  let events = 0, turn = null, phase = "Idle", now = 0, failures = 0;
  let alarm = null, stored = null, other = null;
  /** What the worker's onod has not sent yet. */
  let log = [];
  /** When the transcript was last written, and whether onod has yet to say so. */
  let wroteAt = 0, unsent = false;
  /** { attempt, stage, message } of the open attempt. */
  let sent = null;
  /** The spec remembers what a supervision was told after it has gone. */
  let left = [];
  /** By message ID, in the order they were set. */
  const numbers = new Map();

  const nameOf = session => Object.keys(ids).find(name => ids[name] === session);
  const worker = () => w.state.sessions.get(ids.Worker);
  const silence = () => worker()?.silence ?? null;
  const holder = () => {
    const { orchestrator } = w.state.projects.get(project);
    return orchestrator === "vacant" ? null : nameOf(orchestrator.session);
  };
  const isArchived = () => w.state.projects.get(project).archived;
  const isOnline = () => w.state.hosts.get("h").online;
  const firstEnded = () => w.state.sessions.get(ids.First).ended !== null;
  const isDeleted = () => hasWorker && worker().archived;
  const known = () => {
    if (!hasWorker) return "Idle";
    const { ended, blocks, activeTurn, ready } = worker();
    return ended ? "Ended" : blocks.size > 0 ? "Blocked" : activeTurn !== null && !ready ? "Working" : "Idle";
  };
  const gateIsOpen = () => hasWorker && worker().activeTurn !== null && worker().ready;
  const targetOf = target => "session" in target ? "Named" : "Role";
  const links = () => [...w.state.supervisions.values()].filter(other => other.worker === ids.Worker)
    .map(({ target, toldSilence }) => ({ target: targetOf(target), toldSilence }));
  const hasLink = name => links().some(({ target }) => target === name);
  const told = () => [
    ...links().filter(({ toldSilence }) => toldSilence === silence().since).map(({ target }) => target),
    ...left.filter(({ since, target }) => since === silence().since && !hasLink(target)).map(({ target }) => target),
  ];

  const messageOf = ({ message, source, target }) => source.type === "timer" ? { Fired: numbers.get(message) }
    : { Silent: [ticks(Number(source.eventId.split(".").at(-1))), targetOf(target)] };
  const isNamedBy = pending => mail => pending.mail.source.type === "wake"
    ? mail.source.type === "signal" && pending.mail.source.events.includes(mail.source.eventId) : mail.message === pending.mail.message;
  const attempt = () => {
    const isIt = ({ key }) => key.attempt === sent?.key.attempt;
    const undecided = w.state.unresolved.find(isIt);
    const pending = undecided ?? w.state.inFlight.find(isIt);
    if (!pending) return null;
    return { message: sent.message, to: nameOf(pending.key.session), stage: undecided ? "Undecided" : sent.stage };
  };
  const waiting = () => {
    const open = w.state.inFlight.filter(({ key }) => key.attempt === sent?.key.attempt);
    return w.state.mailbox.filter(mail => !open.some(pending => isNamedBy(pending)(mail)));
  };
  const readerOf = ({ target }) => "session" in target ? "First" : holder();
  const isTimer = message => "Fired" in message;

  /** What Store.commit in ono-worker does with the times that were asked for. */
  const setAlarm = (asked, fired = false) => {
    const times = [...asked.filter(at => at < FAR), ...(fired || stored === null ? [] : [stored])];
    if (!times.length) {
      stored = null;
      return;
    }
    const at = Math.min(...times);
    if (fired || stored !== at || at <= w.clock) alarm = at;
    stored = at;
  };
  const asks = () => w.effects.flatMap(effect => effect.type === "alarm" ? [effect.at] : []);
  const input = (value, fired = false) => {
    w.must(value);
    setAlarm(asks(), fired);
  };
  const command = (name, args) => input({ type: "command", command: { name, args } });

  /** The log comes in one step of the spec. What an event in the middle asked for a silence that is over does not count. */
  const flush = () => {
    const asked = [];
    for (const event of log) {
      w.hears(ids.Worker, `e${++events}`, event);
      asked.push(...asks().map(at => ({ at, isSilence: silence() !== null })));
    }
    log = [];
    setAlarm(asked.filter(({ isSilence }) => !isSilence || silence() !== null).map(({ at }) => at));
  };
  const tellActivity = () => {
    unsent = false;
    const quietSeconds = (w.clock - wroteAt * TICK) / 1000;
    input({ type: "activity", host: "h", sessions: [{ session: ids.Worker, quietSeconds }] });
  };
  const does = (next, event) => {
    phase = next;
    if (hasActivity) wroteAt = now;
    unsent = false;
    log = [...log, event];
    if (isOnline() && log.length === 1) flush();
    return true;
  };

  /** Its tab is free. The attempt that it is sent then, or null. */
  const ready = name => {
    w.hears(ids[name], `e${++events}`, { type: "ready" });
    const [effect] = w.effects.filter(({ type, delivery }) => type === "deliver" && delivery.session === ids[name]);
    return effect ? effect.delivery : null;
  };
  const answer = result => {
    const { message, session, attempt: id } = sent.key;
    input({ type: "reply", key: { message, session, attempt: id }, result });
  };
  const setHolder = name => {
    if (name === null) {
      const session = ids[holder()];
      command("projects_move", { sessions: [session], projectId: null });
      command("projects_move", { sessions: [session], projectId: project });
    } else command("projects_orchestrate", { projectId: project, session: ids[name] });
    unwatch();
  };
  const comes = () => {
    if (other !== null && other <= w.clock) other = null;
    input({ type: "alarm" }, true);
  };

  const steps = {
    time_passes() {
      if (now >= horizon || (hasWorker && isOnline() && (log.length > 0 || unsent))) return false;
      now += 1;
      w.clock = now * TICK;
    },
    alarm_comes() {
      if (alarm === null || alarm > w.clock) return false;
      alarm = null;
      comes();
    },
    alarm_comes_again: comes,
    alarm_is_given_up() {
      if (failures >= givesUp || alarm === null || alarm > w.clock) return false;
      alarm = null;
      failures += 1;
    },
    something_happens() {
      if (hasWorker && isOnline() && log.length === 0 && known() !== "Ended") {
        w.hears(ids.Worker, `e${++events}`, { type: "gap" });
        setAlarm(asks());
      } else command("projects_update", { projectId: project, pinned: true });
    },
    restarts() {
      w.state = structuredClone(w.state);
    },
    writes() {
      if (!hasActivity || phase !== "Working" || wroteAt >= now) return false;
      wroteAt = now;
      unsent = true;
      if (isOnline() && log.length === 0) tellActivity();
    },
    activity_arrives() {
      if (!isOnline() || log.length > 0 || !unsent) return false;
      tellActivity();
    },
    turn_starts() {
      if (!hasWorker || phase !== "Idle") return false;
      // onod names a turn by its first event.
      turn = `e${events + log.length + 1}`;
      return does("Working", { type: "working" });
    },
    turn_ends: () => phase === "Working" && does("Idle", { type: "turn_ended", turn, outcome: "completed", subagents: 0, asked: false }),
    blocks: () => phase === "Working" && does("Blocked", { type: "blocked", record: null, on: "permission" }),
    person_answers: () => phase === "Blocked" && does("Working", { type: "unblocked", record: null }),
    rest_is_reported: () => phase === "Working" && does("Working", { type: "resting", turn }),
    tab_ends() {
      if (!hasWorker || phase === "Ended" || (attempt() && holder() === "Worker")) return false;
      return does("Ended", { type: "ended", reason: "normal", stranded: false, evidence: null });
    },
    disconnects() {
      if (!hasWorker || !hasTrouble || !isOnline()) return false;
      input({ type: "connection", host: { id: "h", online: false } });
    },
    reconnects() {
      if (isOnline()) return false;
      input({ type: "connection", host: { id: "h", online: true } });
    },
    log_arrives() {
      if (!isOnline() || log.length === 0) return false;
      flush();
    },
    supervise(target) {
      if (target !== "Named" || !hasWorker || !hasNamed || attempt() || hasLink(target) || known() === "Ended" || firstEnded()) return false;
      superviseByName();
      setAlarm(asks());
      left = left.filter(entry => entry.target !== target);
    },
    unsupervise(target) {
      const found = [...w.state.supervisions.values()].find(entry => entry.worker === ids.Worker && targetOf(entry.target) === target);
      if (!found) return false;
      if (found.toldSilence !== undefined) left = [...left, { target, since: found.toldSilence }];
      command("agents_unsupervise", { supervisionId: found.id });
    },
    first_ends() {
      if (!hasNamed || firstEnded()) return false;
      const isNew = hasLink("Named") && !hasLink("Role");
      left = isNew ? [] : left.filter(({ target }) => target !== "Named");
      w.hears(ids.First, `e${++events}`, { type: "ended", reason: "normal", stranded: false, evidence: null });
      setAlarm(asks());
    },
    gate_opens() {
      if (!isOnline() || log.length === 0 || phase !== "Idle" || known() !== "Working" || holder() === "Worker") return false;
      input({ type: "confirmed", key: { message: "old", session: ids.Worker, attempt: "old" }, gateOpen: true });
    },
    delete_worker() {
      if (!hasWorker || !hasTrouble || !isOnline() || isDeleted() || known() === "Ended" || holder() === "Worker") return false;
      command("agents_delete", { agentId: ids.Worker, mode: "archive" });
    },
    delete_fails() {
      if (!isDeleted() || known() === "Ended") return false;
      const [request] = [...w.state.pendingHostCommands].find(([, { command: { name } }]) => name === "agents_delete");
      input({ type: "host_result", request, session: ids.Worker, result: { type: "failed", code: "busy", message: "busy" } });
    },
    role_changes(to) {
      const name = to === "None" ? null : to.Some;
      const isWorkerLed = holder() === "Worker";
      if (name === holder() || attempt() || isArchived()) return false;
      if (isWorkerLed && (name === null || !hasLink("Role"))) return false;
      if ((name === "Second" && !hasSecond) || (name === "First" && firstEnded())) return false;
      if (name === "Worker" && (!hasWorker || known() === "Ended" || isDeleted() || gateIsOpen())) return false;
      if (name === "Worker") {
        const reports = [...waiting()].filter(({ source }) => source.type === "signal").map(({ target }) => targetOf(target));
        const isNamedToo = holder() === "First" && !reports.includes("Named");
        if (reports.includes("Role")) left = left.filter(({ target }) => target === "Named" && !isNamedToo);
      }
      setHolder(name);
    },
    delivery_starts(message) {
      const mails = waiting();
      if (attempt() || mails.length !== 1 || !isSame(messageOf(mails[0]), message)) return false;
      const to = readerOf(mails[0]);
      if (to === null || (to === "Worker" && (!isOnline() || log.length > 0 || phase !== "Idle"))) return false;
      const key = ready(to);
      if (key) sent = { key, message, stage: "Sent" };
    },
    delivery_is_refused() {
      if (attempt()?.stage !== "Sent") return false;
      answer({ type: "busy", state: "working" });
      sent = { ...sent, stage: "Refused" };
    },
    delivery_is_repeated() {
      const open = attempt();
      if (open?.stage !== "Refused") return false;
      if (open.to === "Worker" && (!isOnline() || log.length > 0 || phase !== "Idle")) return false;
      // If it is another attempt, or none, that shows.
      const key = ready(open.to);
      sent = { ...sent, stage: key?.attempt === sent.key.attempt ? "Sent" : "Refused" };
    },
    delivery_is_given_up() {
      const open = attempt();
      if (open?.stage !== "Sent" || !isTimer(open.message)) return false;
      const { message, session, attempt: id } = sent.key;
      input({ type: "unresolved", key: { message, session, attempt: id } });
    },
    delivery_lands() {
      const open = attempt();
      if (!open || open.stage === "Refused") return false;
      const { message, session, attempt: id } = sent.key;
      if (open.stage === "Undecided") input({ type: "taken", key: { message, session, attempt: id } });
      else answer({ type: "delivered" });
    },
    delivery_returns() {
      if (attempt()?.stage !== "Undecided") return false;
      const { message, session, attempt: id } = sent.key;
      input({ type: "settle", settle: { message, session, attempt: id, action: "release" } });
    },
    set_timer(delay) {
      if (isArchived() || numbers.size >= maxSets) return false;
      const before = new Set(w.state.timers.keys());
      command("projects_timer_set", { projectId: project, name: numbers.size % 2 ? "CI" : "ci", minutes: delay * TICK / 60_000, note: "look" });
      numbers.set([...w.state.timers.keys()].find(id => !before.has(id)), numbers.size + 1);
    },
    cancel_timer() {
      const open = attempt();
      if (!w.state.timers.size && !waiting().some(({ source }) => source.type === "timer") && !(open && isTimer(open.message))) return false;
      command("projects_timer_cancel", { projectId: project, name: "ci" });
    },
    archive_project() {
      if (maxSets === 0 || isArchived()) return false;
      command("projects_update", { projectId: project, archived: true });
    },
    restore_project() {
      if (!isArchived()) return false;
      command("projects_update", { projectId: project, archived: false });
    },
    other_deadline(delay) {
      if (!hasOther || other !== null) return false;
      // As Machine.issue in ono-worker, which asks for this time only.
      other = w.clock + delay * TICK;
      w.state = { ...w.state, records: new Map(w.state.records).set(`r${other}`, { worker: "w", turn: "t", expiresAt: other }) };
      setAlarm([other]);
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot: () => ({
      now,
      phase,
      ...(hasWorker && { online: isOnline() }),
      behind: log.length > 0,
      wrote_at: wroteAt,
      unsent,
      known: known(),
      // Without a silence there is nothing that they could be compared with.
      ...(silence() && {
        since: ticks(silence().since), written: ticks(silence().written ?? silence().since), told: told(),
      }),
      ...(silence() && silence().notBefore > silence().since && { not_before: ticks(silence().notBefore) }),
      deleted: isDeleted(),
      links: links().map(({ target }) => target),
      gate_open: gateIsOpen(),
      first_ended: firstEnded(),
      holder: some(holder()),
      archived: isArchived(),
      timers: [...w.state.timers.values()].map(({ id, dueAt }) => ({ id: numbers.get(id), due: ticks(dueAt) })),
      sets: numbers.size,
      other: some(w.state.records.size ? ticks(Math.min(...[...w.state.records.values()].map(({ expiresAt }) => expiresAt))) : null),
      mailbox: waiting().map(messageOf),
      attempt: some(attempt()),
      alarm: some(alarm === null ? null : ticks(alarm)),
      stored: some(stored === null ? null : ticks(stored)),
      failures,
    }),
  };
}
