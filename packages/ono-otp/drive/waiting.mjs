import { waitsBehind } from "#otp/waiting";
import { completed, World } from "./world.ts";

const MINUTE = 60_000;
const LIMIT = 20 * MINUTE;
const DAY = 24 * 60 * MINUTE;
const NAMES = ["A", "B"];
const READERS = ["First", "Second"];
const some = value => value === null ? "None" : { Some: value };

/**
 * onod, the tabs, the connection and the runtime's alarm belong to the driver, with what Store.commit and Account.alarm do.
 * The rest is read from ono-otp's state and effects, and what a wake says from its text. Fields that only state the spec's
 * properties are left to it. What is stuck is turned off as the code loads (quietStuck): stuck-prompt.spock has that.
 */
export function waitingPrompts({ horizon, limit, hasTrouble, hasRoles, hasDoubt, hasNews, hasSilence, hasSecondTries, isDirect = false }) {
  const TICK = LIMIT / limit;
  const w = new World();
  // Each input comes a moment after the one before, as two silences are told apart by when they began.
  w.tick = 1;
  w.online("h");
  // On a host of their own, which stays online.
  w.online("h2");
  const project = w.project("p");
  const ids = { First: w.open(project, "h2"), Second: w.open(project, "h2") };
  /** Of a worker nobody is to hear anything else. */
  const openWorker = (name, host, on) => {
    w.command({ name: "agents_create", args: {
      idempotencyKey: name, harness: "claude", workspace: `file://${host}/w`, projectId: project, superviseOn: [on],
    } });
    ids[name] = w.response.session.id;
    for (const { request } of w.state.pendingHostCommands.values()) {
      w.must({ type: "host_result", request, session: ids[name], result: { type: "ok" } });
    }
  };
  openWorker("Worker", "h", "silent");
  openWorker("Other", "h2", "completed");
  const unwatch = () => {
    for (const worker of [ids.First, ids.Second]) w.command({ name: "agents_unsupervise", args: { worker } });
  };
  /** In minutes. null: no silence is reported. */
  const reportSilence = silentAfterMinutes => {
    const { projects } = w.state;
    w.state = { ...w.state, projects: new Map(projects).set(project, { ...projects.get(project), silentAfterMinutes }) };
  };
  reportSilence(null);
  w.promote(project, ids.First);
  unwatch();

  let events = 0, now = 0, up = true, late = false, turn = null, own = null, stored = null, otherTurn = null;
  const news = new Set();
  /** How often onod was asked about an attempt at a wake and has not answered. */
  const unanswered = new Map();
  /** Wakes that were refused, and perhaps typed all the same. */
  const left = { First: null, Second: null };

  w.hears(ids.Other, otherTurn = `e${++events}`, { type: "working" });
  // The hosts have caught up, and the spec begins.
  w.clock += 2 * MINUTE;
  w.must({ type: "alarm" });
  const START = w.clock;
  /** Up, since an alarm must not come early. The minute after a reconnect is a tick for the spec, and some seconds are none. */
  const ticks = at => Math.ceil((at - START - MINUTE / 2) / TICK);
  /** The spec ends before anything else is due: an attempt, for example, is kept for a day. */
  const FAR = START + 20 * TICK;

  const nameOf = session => Object.keys(ids).find(name => ids[name] === session);
  const worker = () => w.state.sessions.get(ids.Worker);
  const holder = () => {
    const { orchestrator } = w.state.projects.get(project);
    return orchestrator === "vacant" ? null : nameOf(orchestrator.session);
  };
  const isOnline = () => w.state.hosts.get("h").online;
  const isKnown = () => worker().activeTurn !== null;
  const caughtUpAt = () => w.state.catchingUp.get("h") ?? null;
  const submission = name => {
    const found = [...w.state.submissions].find(([, { requestId }]) => requestId === name);
    return found ? { message: found[0], ...found[1] } : null;
  };
  const attemptAt = name => w.state.inFlight.find(({ key }) => key.message === submission(name)?.message);
  const prompt = name => {
    const status = submission(name)?.status;
    if (status === undefined) return "Unsent";
    if (status === "unconfirmed") return "Undecided";
    if (status !== "queued") return "Over";
    const attempt = attemptAt(name);
    return attempt ? attempt.refused ? "Refused" : "Sent" : "Queued";
  };
  const isTold = name => w.state.toldWaits.get(submission(name)?.message) === project;
  const isAny = (...states) => NAMES.some(name => states.includes(prompt(name)));
  const isAged = name => (attemptAt(name)?.startedAt ?? Infinity) + DAY <= w.clock;
  const waits = matches => w.state.mailbox.some(({ source }) => source.type === "signal" && matches(source));
  const isSilenceUnread = () => waits(({ kind }) => kind === "silent");
  const isOtherUnread = () => waits(source => source.worker === ids.Other);
  /** What names the silence of this turn, or null between turns. */
  const silentSince = () => worker().silence?.since ?? null;
  const isSilenceTold = () => silentSince() !== null && [...w.state.supervisions.values()]
    .some(({ worker: id, target, toldSilence }) => id === ids.Worker && "orchestratorOf" in target && toldSilence === silentSince());

  // ─── Wakes ─────────────────────────────────────────────────────────────────

  const wakeOf = name => w.state.inFlight.findLast(({ key, mail }) => mail.source.type === "wake" && key.session === ids[name]) ?? null;
  /** The prompts in the text of a wake, which has to say how long the oldest has waited. */
  const saysOf = ({ text, createdAt }) => {
    if (/text of/.test(text)) throw new Error("a wake has the text of a prompt");
    const found = /\bprompts? (?:has waited|wait, the oldest) for (\d+) minutes?, now behind .+?: ([AB](?:, [AB])*)/.exec(text);
    if (!found) {
      if (/prompt/.test(text)) throw new Error(`not understood: ${text}`);
      return [];
    }
    const says = found[2].split(", ");
    const oldest = Math.min(...says.map(name => submission(name).createdAt));
    if (Number(found[1]) !== Math.floor((createdAt - oldest) / MINUTE)) throw new Error(`not the age of the oldest: ${text}`);
    return says;
  };
  const describe = ({ key, mail, refused }) => {
    const { events: named } = mail.source;
    const says = saysOf(mail);
    return {
      names: NAMES.filter(name => named.includes(`${submission(name)?.message}.waiting.${project}`)),
      says,
      silence: named.includes(`${ids.Worker}.silent.${silentSince()}`),
      other: named.some(id => news.has(id)),
      refused: refused === true,
      twice: hasSecondTries && says.length > 0 && unanswered.get(key.attempt) > 1,
    };
  };

  // ─── Inputs ────────────────────────────────────────────────────────────────

  /** What Store.commit in ono-worker does with the times that were asked for. */
  const setAlarm = isFired => {
    const asked = w.effects.flatMap(effect => effect.type === "alarm" && effect.at < FAR ? [effect.at] : []);
    const times = [...asked, ...(isFired || stored === null ? [] : [stored])];
    stored = times.length ? Math.min(...times) : null;
  };
  const input = (value, isFired = false) => {
    w.must(value);
    setAlarm(isFired);
    for (const { type, delivery } of w.effects) {
      if (type === "deliver") unanswered.set(delivery.attempt, (unanswered.get(delivery.attempt) ?? 0) + 1);
    }
  };
  const command = (name, args) => input({ type: "command", command: { name, args } });
  const hears = (session, event, id = `e${++events}`) => input({ type: "event", event: w.event(session, id, event) });
  const connection = online => input({ type: "connection", host: { id: "h", online } });
  const answer = (key, result) => {
    input({ type: "reply", key, result });
    unanswered.set(key.attempt, unanswered.get(key.attempt) - 1);
  };

  /** What onod says of its turns until ono-worker knows of them. */
  const flush = () => {
    late = false;
    const { activeTurn } = worker();
    if (activeTurn !== null && activeTurn !== turn) hears(ids.Worker, completed(activeTurn));
    if (turn !== null && !isKnown()) {
      turn = `e${events + 1}`;
      hears(ids.Worker, { type: "working" });
    }
  };
  const does = () => {
    if (up && !late) flush();
    else late = true;
  };
  const isHeard = () => up && !late;

  const steps = {
    time_passes() {
      if (now >= horizon || (up && late)) return false;
      now += 1;
      w.clock += TICK;
    },
    alarm_comes(isSilent) {
      const canBeSilent = hasSilence && isKnown() && isOnline() && isHeard() && !isSilenceTold() && holder() !== "Worker"
        && (caughtUpAt() ?? 0) <= w.clock;
      if (isSilent && !canBeSilent) return false;
      if (isOnline() && !up) connection(false);
      if (isSilent) reportSilence(0);
      input({ type: "alarm" }, true);
      reportSilence(null);
    },
    turn_starts(by) {
      const name = by === "None" ? null : by.Some;
      if (turn !== null || (name !== null && prompt(name) !== "Sent")) return false;
      turn = "new";
      own = name;
      does();
    },
    turn_ends() {
      if (turn === null || isAny("Sent")) return false;
      turn = null;
      own = null;
      does();
    },
    connection_dies() {
      if (!hasTrouble || !up) return false;
      up = false;
    },
    disconnects() {
      if (!hasTrouble || !isOnline()) return false;
      up = false;
      connection(false);
    },
    reconnects() {
      if (up) return false;
      up = true;
      late = true;
      connection(true);
    },
    log_arrives() {
      if (!up || !late) return false;
      flush();
    },
    prompt_comes(name) {
      if (prompt(name) !== "Unsent" || holder() === "Worker" || (name === "B" && prompt("A") === "Unsent")) return false;
      command("agents_prompt", { agentId: ids.Worker, requestId: name, text: `text of ${name}` });
      const said = JSON.stringify(w.response.waitsBehind);
      const ahead = name === "B" && ["Queued", "Refused"].includes(prompt("A")) ? 1 : 0;
      const expected = JSON.stringify(isOnline() && isKnown() ? { turn: worker().activeTurn, ahead } : null);
      if (said !== expected) throw new Error(`agents_prompt answered ${said} and not ${expected}`);
    },
    prompt_is_sent(name) {
      if (!["Queued", "Refused"].includes(prompt(name)) || (name === "B" && !["Unsent", "Over"].includes(prompt("A")))) return false;
      if (!isHeard() || turn !== null || isAny("Sent", "Undecided") || NAMES.some(isAged)) return false;
      hears(ids.Worker, { type: "ready" });
    },
    prompt_is_confirmed(name) {
      if (prompt(name) !== "Sent" || own !== name || !isHeard()) return false;
      answer(attemptAt(name).key, { type: "delivered" });
    },
    prompt_is_refused(name) {
      if (prompt(name) !== "Sent" || turn === null || own === name || !isHeard()) return false;
      answer(attemptAt(name).key, { type: "busy", state: "working" });
    },
    prompt_is_being_typed(name) {
      if (!hasDoubt || !["Sent", "Refused"].includes(prompt(name)) || turn !== null || !isHeard()) return false;
      answer(attemptAt(name).key, { type: "busy", state: "typing" });
    },
    prompt_is_given_up(name) {
      if (!hasDoubt || prompt(name) !== "Sent" || !isHeard()) return false;
      input({ type: "unresolved", key: attemptAt(name).key });
    },
    attempt_ages(name) {
      if (!hasDoubt || !["Sent", "Refused"].includes(prompt(name)) || isAged(name)) return false;
      const attempt = attemptAt(name);
      const old = { ...attempt, startedAt: w.clock - DAY };
      w.state = { ...w.state, inFlight: w.state.inFlight.map(other => other === attempt ? old : other) };
    },
    prompt_is_settled(name, isRead) {
      if (prompt(name) !== "Undecided") return false;
      const { key } = w.state.unresolved.find(({ key: { message } }) => message === submission(name).message);
      if (own === name) own = null;
      input({ type: "settle", settle: { ...key, action: isRead ? "read" : "release" } });
    },
    prompt_is_cancelled(name) {
      if (prompt(name) !== "Queued") return false;
      command("agents_cancel", { agentId: ids.Worker, submissionId: name });
    },
    role_changes(to) {
      const name = to === "None" ? null : to.Some;
      if (!hasRoles || name === holder() || (name === null && holder() === "Worker")) return false;
      if (name === "Worker" && isSilenceUnread()) return false;
      if (name === null) {
        const session = ids[holder()];
        command("projects_move", { sessions: [session], projectId: null });
        command("projects_move", { sessions: [session], projectId: project });
      } else command("projects_orchestrate", { projectId: project, session: ids[name] });
      unwatch();
    },
    other_news_comes() {
      if (!hasNews || isOtherUnread()) return false;
      const id = `e${++events}`;
      news.add(id);
      hears(ids.Other, completed(otherTurn), id);
      otherTurn = `e${events + 1}`;
      hears(ids.Other, { type: "working" });
    },
    tab_is_free(name) {
      if (name === "Worker" || (name === "Second" && !hasRoles) || w.state.sessions.get(ids[name]).ready) return false;
      // By now onod has answered for what it was given before.
      left[name] = null;
      const open = wakeOf(name);
      if (open) unanswered.set(open.key.attempt, 0);
      hears(ids[name], { type: "ready" });
    },
    wake_is_refused(name) {
      const open = wakeOf(name);
      if (!open || open.refused) return false;
      const { twice } = describe(open);
      answer(open.key, { type: "busy", state: "working" });
      left[name] = twice && wakeOf(name) === null ? { ...open, isTwice: true } : null;
    },
    wake_is_read(name) {
      const open = wakeOf(name);
      if (!open || open.refused) return false;
      left[name] = null;
      answer(open.key, { type: "delivered" });
    },
    refused_wake_is_read(name) {
      const refused = left[name] ?? null;
      if (!refused) return false;
      left[name] = null;
      answer(refused.key, { type: "delivered" });
    },
  };

  const isSaid = () => NAMES.some(isTold)
    || READERS.some(name => left[name] !== null || (wakeOf(name) !== null && saysOf(wakeOf(name).mail).length > 0));
  /** As next_to_a_notice in the spec. */
  const isStraight = (action, [first]) => ["time_passes", "alarm_comes", "prompt_comes"].includes(action)
    || (action === "turn_starts" && first === "None") || (action === "tab_is_free" && first === "First");
  const byReader = of => ["First", "Second", "Worker"].map(name => [name, some(name === "Worker" ? null : of(name))]);

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      if (isDirect && !isSaid() && !isStraight(action, args)) return false;
      return steps[action](...args) !== false;
    },
    snapshot: () => ({
      now, turn: turn !== null, own: some(own), up, online: isOnline(), late, known: isKnown(),
      over: isKnown() && worker().activeTurn !== turn,
      prompts: NAMES.map(name => [name, prompt(name)]),
      born: NAMES.map(name => [name, submission(name) ? ticks(submission(name).createdAt) : 0]),
      aged: NAMES.filter(isAged),
      catching_up: some(caughtUpAt() === null ? null : ticks(caughtUpAt())),
      told: NAMES.filter(isTold),
      behind: NAMES.filter(name => submission(name) && waitsBehind(w.state, submission(name).message) !== null),
      holder: some(holder()),
      silence: isSilenceUnread(), told_silence: isSilenceTold(), other: isOtherUnread(),
      free: READERS.filter(name => w.state.sessions.get(ids[name]).ready),
      wakes: byReader(name => wakeOf(name) && describe(wakeOf(name))),
      left: byReader(name => left[name] && { ...describe(left[name]), twice: true }),
      stored: some(stored === null ? null : ticks(stored)),
    }),
  };
}
