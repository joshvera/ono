import { deadlines } from "#otp/waiting";
import { World } from "./world.ts";

const LIMIT = 20 * 60_000;
const MINUTE = 60_000;
const some = value => value === null ? "None" : { Some: value };
const NAMES = ["A", "B"];

/**
 * onod, the worker's tab and the connection belong to the driver. The rest is read from ono-otp's state. Fields that only
 * state the spec's properties are left to it. An alarm can come at any time there, and due is what it is asked for.
 */
export function waitingPrompts({ horizon, limit, hasTrouble, hasRoles, isDirect = false }) {
  const TICK = LIMIT / limit;
  /** Up, since an alarm must not come early. The minute after a reconnect is a tick for the spec. */
  const ticks = ms => Math.ceil(ms / TICK);
  const w = new World();
  w.tick = 0;
  w.online("h");
  // On a host of their own, which stays online.
  w.online("h2");
  const project = w.project("p");
  const ids = { First: w.open(project, "h2"), Second: w.open(project, "h2"), Worker: w.open(project, "h") };
  /** Of the worker's events nobody is to hear but of its silence, and of the others nothing. */
  const unwatch = () => {
    w.state = { ...w.state, supervisions: new Map([...w.state.supervisions].filter(([, { worker }]) => worker === ids.Worker)
      .map(([id, supervision]) => [id, { ...supervision, on: ["silent"] }])) };
  };
  w.command({ name: "projects_update", args: { projectId: project, silentAfterMinutes: null } });
  w.promote(project, ids.First);
  unwatch();

  let events = 0, silences = 0, now = 0, up = true, late = false, turn = null, own = null, isRefused = false;

  const nameOf = session => Object.keys(ids).find(name => ids[name] === session);
  const worker = () => w.state.sessions.get(ids.Worker);
  const holder = () => {
    const { orchestrator } = w.state.projects.get(project);
    return orchestrator === "vacant" ? null : nameOf(orchestrator.session);
  };
  const isOnline = () => w.state.hosts.get("h").online;
  const submissions = () => new Map([...w.state.submissions].map(([message, { requestId, status }]) => [requestId, { message, status }]));
  const messageOf = name => submissions().get(name)?.message;
  const attemptAt = name => w.state.inFlight.find(({ key }) => key.message === messageOf(name));
  const prompt = name => {
    const status = submissions().get(name)?.status;
    if (status === undefined) return "Unsent";
    if (status !== "queued") return "Over";
    const attempt = attemptAt(name);
    return attempt ? attempt.refused ? "Refused" : "Sent" : "Queued";
  };
  const isOpen = name => ["Queued", "Sent", "Refused"].includes(prompt(name));
  const isAnySent = () => NAMES.some(name => prompt(name) === "Sent");
  const nameIn = eventId => NAMES.find(name => eventId === `${messageOf(name)}.waiting.${project}`);
  const notices = () => w.state.mailbox.filter(({ source }) => source.kind === "waiting").map(({ source }) => nameIn(source.eventId));
  const wake = () => w.state.inFlight.find(({ mail }) => mail.source.type === "wake");

  /** What only waits for a host is stuck-prompt.spock, and what a silence itself does is role-timer.spock. */
  const input = value => {
    w.must(value);
    w.state = { ...w.state, stuck: new Map(), mailbox: w.state.mailbox.filter(({ source }) => source.kind !== "silent") };
  };
  const command = (name, args) => input({ type: "command", command: { name, args } });
  const hears = (session, event) => input({ type: "event", event: w.event(session, `e${++events}`, event) });
  const connection = online => input({ type: "connection", host: { id: "h", online } });
  const answer = (key, result) => input({ type: "reply", key, result });

  /** What onod says of its turns until ono-worker knows of them. */
  const flush = () => {
    late = false;
    const { activeTurn } = worker();
    if (activeTurn !== null && activeTurn !== turn) {
      hears(ids.Worker, { type: "turn_ended", turn: activeTurn, outcome: "completed", subagents: 0, asked: false });
    }
    if (turn !== null && worker().activeTurn === null) {
      turn = `e${events + 1}`;
      hears(ids.Worker, { type: "working" });
    }
  };
  const does = () => {
    if (up && !late) flush();
    else late = true;
  };

  const steps = {
    time_passes() {
      if (now >= horizon || (up && late)) return false;
      now += 1;
      w.clock = now * TICK;
    },
    alarm_comes(isSilent) {
      if (isSilent && (worker().activeTurn === null || !isOnline() || !up || late || holder() === "Worker")) return false;
      if (isOnline() && !up) connection(false);
      if (!isSilent) {
        input({ type: "alarm" });
        return true;
      }
      // As if the last event had come just so long ago, and each time another one.
      const { silence } = worker();
      const patch = change => { w.state = { ...w.state, sessions: new Map(w.state.sessions).set(ids.Worker, { ...worker(), ...change }) }; };
      command("projects_update", { projectId: project, silentAfterMinutes: 1 });
      patch({ silence: { since: w.clock - MINUTE - ++silences, notBefore: w.clock } });
      input({ type: "alarm" });
      patch({ silence });
      command("projects_update", { projectId: project, silentAfterMinutes: null });
    },
    turn_starts(by) {
      const name = by === "None" ? null : by.Some;
      if (turn !== null || (name !== null && prompt(name) !== "Sent")) return false;
      turn = "new";
      own = name;
      does();
    },
    turn_ends() {
      if (turn === null || isAnySent()) return false;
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
      // The answer speaks of the same prompts as a notice.
      const { waitsBehind } = w.response;
      const isBehind = isOnline() && worker().activeTurn !== null;
      if ((waitsBehind !== null) !== isBehind) throw new Error(`agents_prompt answered ${JSON.stringify(waitsBehind)}`);
    },
    prompt_is_sent(name) {
      if (!["Queued", "Refused"].includes(prompt(name)) || (name === "B" && isOpen("A"))) return false;
      if (!up || late || turn !== null || isAnySent()) return false;
      hears(ids.Worker, { type: "ready" });
    },
    prompt_is_confirmed(name) {
      if (prompt(name) !== "Sent" || own !== name || !up || late) return false;
      answer(attemptAt(name).key, { type: "delivered" });
    },
    prompt_is_refused(name) {
      if (prompt(name) !== "Sent" || turn === null || own === name || !up || late) return false;
      answer(attemptAt(name).key, { type: "busy", state: "working" });
    },
    prompt_is_cancelled(name) {
      if (prompt(name) !== "Queued") return false;
      command("agents_cancel", { agentId: ids.Worker, submissionId: name });
    },
    role_changes(to) {
      const name = to === "None" ? null : to.Some;
      if (!hasRoles || name === holder() || wake() || (name === null && holder() === "Worker")) return false;
      if (name === null) {
        const session = ids[holder()];
        command("projects_move", { sessions: [session], projectId: null });
        command("projects_move", { sessions: [session], projectId: project });
      } else command("projects_orchestrate", { projectId: project, session: ids[name] });
      unwatch();
    },
    wake_is_sent() {
      if (wake() || holder() === null || holder() === "Worker") return false;
      const { state } = w;
      hears(ids[holder()], { type: "ready" });
      // Nothing to tell. That the holder is free now is no step of the spec, so it has not happened.
      if (!wake()) {
        w.state = state;
        return false;
      }
      isRefused = false;
      if (/text of/.test(wake().mail.text)) throw new Error("a notice has the text of a prompt");
    },
    wake_is_refused() {
      if (!wake() || isRefused) return false;
      isRefused = true;
      answer(wake().key, { type: "busy", state: "working" });
    },
    wake_is_read() {
      if (!wake() || isRefused) return false;
      answer(wake().key, { type: "delivered" });
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      const isAside = ![...w.state.waits.values()].some(({ told }) => told)
        && !["time_passes", "prompt_comes"].includes(action)
        && !(action === "turn_starts" && args[0] === "None") && !(action === "alarm_comes" && !args[0]);
      if (isDirect && isAside) return false;
      return steps[action](...args) !== false;
    },
    snapshot() {
      const open = wake();
      const asked = deadlines(w.state);
      return {
        now, turn: turn !== null, own: some(own), up, online: isOnline(), late, known: worker().activeTurn !== null,
        prompts: NAMES.map(name => [name, prompt(name)]),
        not_before: NAMES.map(name => {
          const at = w.state.waits.get(messageOf(name))?.notBefore ?? null;
          return [name, some(at === null ? null : ticks(at))];
        }),
        told: NAMES.filter(name => w.state.waits.get(messageOf(name))?.told),
        holder: some(holder()),
        mailbox: notices(),
        wake: some(open ? { names: open.mail.source.events.map(nameIn), to: nameOf(open.key.session), refused: isRefused } : null),
        due: some(asked.length ? ticks(Math.min(...asked)) : null),
      };
    },
  };
}
