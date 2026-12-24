import { World } from "./world.ts";

const LIMIT = 5 * 60_000;
const some = value => value === null ? "None" : { Some: value };
const CAUSES = { unconfirmed: "Unconfirmed", offline: "Offline", composer: "Composer" };

/**
 * onod, the worker's tab, the connection and the runtime's alarm belong to the driver, with what Store.commit and
 * Account.alarm do. The rest is read from ono-otp's state. Fields that only state the spec's properties are left to it.
 */
export function stuckPrompt({ horizon, limit, hasTrouble, hasRoles, hasOther, givesUp }) {
  const TICK = LIMIT / limit;
  /** Up, since an alarm must not come early. The minute that a new cause has to last is a tick for the spec. */
  const ticks = ms => Math.ceil(ms / TICK);
  /** The spec ends before anything else is due: an attempt, for example, is kept for a day. */
  const FAR = 20 * TICK;
  const w = new World();
  w.tick = 0;
  w.online("h");
  // On a host of their own, which stays online.
  w.online("h2");
  const project = w.project("p");
  const ids = { First: w.open(project, "h2"), Second: w.open(project, "h2"), Worker: w.open(project, "h") };
  /** Nobody is to hear of anything else. */
  const unwatch = () => {
    for (const worker of Object.values(ids)) w.command({ name: "agents_unsupervise", args: { worker } });
  };
  w.promote(project, ids.First);
  unwatch();

  let events = 0, now = 0, failures = 0, up = true, behind = false, turn = null;
  let tab = { turn: false, shut: false, ended: false };
  let alarm = null, stored = null, other = null, isRefused = false;

  const nameOf = session => Object.keys(ids).find(name => ids[name] === session);
  const worker = () => w.state.sessions.get(ids.Worker);
  const holder = () => {
    const { orchestrator } = w.state.projects.get(project);
    return orchestrator === "vacant" ? null : nameOf(orchestrator.session);
  };
  const isArchived = () => w.state.projects.get(project).archived;
  const isOnline = () => w.state.hosts.get("h").online;
  const known = () => ({
    turn: worker().activeTurn !== null, shut: w.state.refusals.has(ids.Worker), ended: worker().ended !== null,
  });
  const submission = () => [...w.state.submissions.values()][0];
  const prompt = () => {
    const status = submission()?.status;
    if (status === undefined) return "Unsent";
    if (known().ended) return "Over";
    if (status === "unconfirmed") return "Undecided";
    if (status !== "queued") return "Over";
    return w.state.inFlight.some(({ mail }) => mail.source.type === "prompt") ? "Sent" : "Queued";
  };
  const isOpen = () => ["Queued", "Sent", "Undecided"].includes(prompt());
  const entry = () => [...w.state.stuck.values()][0];
  const alerts = () => w.state.mailbox.filter(({ source }) => source.kind === "stuck");
  const wake = () => w.state.inFlight.find(({ mail }) => mail.source.type === "wake");
  const causeOf = eventId => CAUSES[eventId.split(".").at(-1)];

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
  const input = (value, fired = false) => {
    w.must(value);
    setAlarm(w.effects.flatMap(effect => effect.type === "alarm" ? [effect.at] : []), fired);
  };
  const command = (name, args) => input({ type: "command", command: { name, args } });
  const hears = (session, event) => input({ type: "event", event: w.event(session, `e${++events}`, event) });
  const connection = online => input({ type: "connection", host: { id: "h", online } });

  /** What onod says of its tab until ono-worker knows it. In between a turn hides the composer, as in the one step of the spec. */
  const flush = () => {
    behind = false;
    const before = known();
    if (tab.ended) {
      hears(ids.Worker, { type: "ended", reason: "normal", stranded: false, evidence: null });
      return;
    }
    const turns = () => {
      if (tab.turn === before.turn) return;
      if (tab.turn) turn = `e${events + 1}`;
      hears(ids.Worker, tab.turn ? { type: "working" } : { type: "turn_ended", turn, outcome: "completed", subagents: 0, asked: false });
    };
    if (tab.turn) turns();
    if (tab.shut !== before.shut) input({ type: "composer_refusal", session: ids.Worker, refused: tab.shut });
    if (!tab.turn) turns();
    // Also if it is as it was, something was heard.
    hears(ids.Worker, { type: "gap" });
  };
  const does = change => {
    tab = { ...tab, ...change };
    if (up && !behind) flush();
    else behind = true;
  };
  const canTakeIt = () => up && !behind && !tab.turn && !tab.shut && !tab.ended;

  const comes = () => {
    // As Account.alarm: first the connections that have died. That is a commit of its own, which finds the alarm overdue and
    // sets it again. If nothing is left to do then, it comes once more, for nothing. For the spec that is alarm_comes_again.
    if (isOnline() && !up) w.must({ type: "connection", host: { id: "h", online: false } });
    if (other !== null && other <= w.clock) other = null;
    input({ type: "alarm" }, true);
  };
  const attempt = () => w.state.inFlight.find(({ mail }) => mail.source.type === "prompt").key;

  const steps = {
    time_passes() {
      if (now >= horizon || (up && behind)) return false;
      now += 1;
      w.clock = now * TICK;
    },
    alarm_comes() {
      if (alarm === null || alarm > w.clock) return false;
      alarm = null;
      comes();
    },
    alarm_comes_again() {
      if (prompt() === "Over") return false;
      comes();
    },
    alarm_is_given_up() {
      if (failures >= givesUp || alarm === null || alarm > w.clock) return false;
      alarm = null;
      failures += 1;
    },
    something_happens: () => command("projects_update", { projectId: project, pinned: true }),
    restarts() {
      if ((entry()?.cause ?? null) === null) return false;
      w.state = structuredClone(w.state);
    },
    other_deadline(delay) {
      if (!hasOther || other !== null || !isOpen()) return false;
      // As Machine.issue in ono-worker, which asks for this time only.
      other = w.clock + delay * TICK;
      w.state = { ...w.state, records: new Map(w.state.records).set(`r${other}`, { worker: "w", turn: "t", expiresAt: other }) };
      setAlarm([other]);
    },
    turn_starts(shut) {
      if (!isOpen() || tab.turn || tab.ended || (shut && !tab.shut)) return false;
      does({ turn: true, shut });
    },
    turn_ends() {
      if (!isOpen() || !tab.turn) return false;
      does({ turn: false });
    },
    tab_shuts() {
      if (prompt() === "Over" || tab.shut || tab.ended) return false;
      does({ shut: true });
    },
    tab_is_freed() {
      if (!isOpen() || !tab.shut || tab.ended) return false;
      does({ shut: false });
    },
    tab_ends() {
      if (!isOpen() || tab.ended) return false;
      does({ turn: false, shut: false, ended: true });
    },
    connection_dies() {
      if (!hasTrouble || !up || prompt() === "Over") return false;
      up = false;
    },
    disconnects() {
      if (!hasTrouble || !isOnline() || prompt() === "Over") return false;
      up = false;
      connection(false);
    },
    reconnects() {
      if (up || prompt() === "Over") return false;
      up = true;
      connection(true);
    },
    log_arrives() {
      if (!up || !behind) return false;
      flush();
    },
    delete_worker() {
      if (!hasTrouble || !isOnline() || !isOpen() || worker().archived || holder() === "Worker") return false;
      command("agents_delete", { agentId: ids.Worker, mode: "archive" });
    },
    delete_fails() {
      if (!worker().archived || !isOpen()) return false;
      const [request] = [...w.state.pendingHostCommands].find(([, pending]) => pending.command.name === "agents_delete");
      input({ type: "host_result", request, session: ids.Worker, result: { type: "failed", code: "busy", message: "busy" } });
    },
    prompt_comes() {
      if (prompt() !== "Unsent" || tab.ended || holder() === "Worker") return false;
      command("agents_prompt", { agentId: ids.Worker, requestId: "r", text: "r" });
    },
    prompt_is_sent() {
      if (prompt() !== "Queued" || worker().archived) return false;
      const isLost = isOnline() && !up && !known().turn && !known().shut;
      if (!canTakeIt() && !isLost) return false;
      hears(ids.Worker, { type: "ready" });
    },
    prompt_is_confirmed() {
      if (prompt() !== "Sent" || !canTakeIt()) return false;
      input({ type: "reply", key: attempt(), result: { type: "delivered" } });
    },
    prompt_is_given_up() {
      if (prompt() !== "Sent" || !up || behind) return false;
      input({ type: "unresolved", key: attempt() });
    },
    prompt_is_settled(read) {
      if (prompt() !== "Undecided") return false;
      input({ type: "settle", settle: { ...w.state.unresolved[0].key, action: read ? "read" : "release" } });
    },
    prompt_is_cancelled() {
      if (prompt() !== "Queued") return false;
      command("agents_cancel", { agentId: ids.Worker, submissionId: "r" });
    },
    role_changes(to) {
      const name = to === "None" ? null : to.Some;
      if (!hasRoles || name === holder() || prompt() === "Over" || wake() || isArchived()) return false;
      if (name === null && holder() === "Worker") return false;
      if (name === "Worker" && (known().ended || worker().archived)) return false;
      if (name === null) {
        const session = ids[holder()];
        command("projects_move", { sessions: [session], projectId: null });
        command("projects_move", { sessions: [session], projectId: project });
      } else command("projects_orchestrate", { projectId: project, session: ids[name] });
      unwatch();
    },
    archive_project() {
      if (!hasRoles || isArchived() || !isOpen()) return false;
      command("projects_update", { projectId: project, archived: true });
    },
    restore_project() {
      if (!isArchived() || !isOpen()) return false;
      command("projects_update", { projectId: project, archived: false });
    },
    wake_is_sent(cause) {
      if (wake() || holder() === null || !alerts().some(({ source }) => causeOf(source.eventId) === cause)) return false;
      isRefused = false;
      hears(ids[holder()], { type: "ready" });
    },
    wake_is_refused() {
      if (!wake() || isRefused) return false;
      isRefused = true;
      input({ type: "reply", key: wake().key, result: { type: "busy", state: "working" } });
    },
    wake_is_repeated() {
      if (!wake() || !isRefused) return false;
      const { attempt: id } = wake().key;
      hears(ids[holder()], { type: "ready" });
      // If it is another attempt, or none, that shows.
      isRefused = wake()?.key.attempt !== id;
    },
    wake_is_read() {
      if (!wake() || isRefused) return false;
      input({ type: "reply", key: wake().key, result: { type: "delivered" } });
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot() {
      const found = entry();
      const open = wake();
      const isWatched = found !== undefined && found.since !== null;
      return {
        now, tab, up, online: isOnline(), behind, known: known(), deleted: worker().archived, prompt: prompt(),
        watched: isWatched,
        stuck: some(found?.cause ? CAUSES[found.cause] : null),
        ...(isWatched && { since: ticks(found.since) }),
        ...(found?.cause && { not_before: ticks(found.notBefore) }),
        // Of a prompt that is over nothing is kept.
        ...(found && { told: found.told.map(cause => CAUSES[cause]) }),
        holder: some(holder()),
        archived: isArchived(),
        mailbox: alerts().map(({ source }) => causeOf(source.eventId)),
        wake: some(open ? { cause: causeOf(open.mail.source.events[0]), to: nameOf(open.key.session), refused: isRefused } : null),
        other: some(other === null ? null : ticks(other)),
        alarm: some(alarm === null ? null : ticks(alarm)),
        stored: some(stored === null ? null : ticks(stored)),
        failures,
      };
    },
  };
}
