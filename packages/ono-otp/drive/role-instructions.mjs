import { World } from "./world.ts";

const some = value => value === null ? "None" : { Some: value };
/** Spock's Option as an argument. */
const given = option => option === "None" || option === null ? null : option.Some;
const ROLES = { orchestrator: "Orchestrator", worker: "Worker" };
const FIELDS = { Shared: "instructions", ForOrchestrator: "orchestratorInstructions", ForWorkers: "workerInstructions" };
/** Each number is another text, and 0 is none. */
const written = (kind, text) => text === 0 ? "" : `${kind} ${text}.`;
const readFrom = (instructions, kind) => Number(new RegExp(`\\b${kind} (\\d+)\\.`).exec(instructions ?? "")?.[1] ?? 0);

/**
 * onod belongs to the driver: it takes one effect after the other, keeps the last assignment that it was sent, and opens a tab with the one that
 * it has by then. The rest is read from ono-otp's state, and the texts of an assignment from its instructions, as an agent would find them.
 */
export function roleInstructions({ texts: last }) {
  const w = new World();
  w.online();
  const places = { Here: w.project("here"), There: w.project("there") };
  // Each ends and is resumed as another session.
  const ids = { First: w.open(places.Here), Second: w.open(places.Here) };
  const names = Object.keys(ids);
  w.command({ name: "projects_update", args: {
    projectId: places.There, ...Object.fromEntries(Object.entries(FIELDS).map(([kind, field]) => [field, written(kind, last + 1)])),
  } });
  const has = new Map(Object.values(ids).map(id => [id, w.state.sessions.get(id).assignment]));
  let fresh = [], changed = null, sent = new Map(), opened = new Map(), ends = 0;

  const session = name => w.state.sessions.get(ids[name]);
  const isOpen = name => session(name).ended === null;
  const placeOf = projectId => Object.keys(places).find(place => places[place] === projectId) ?? null;
  const isUp = () => w.state.hosts.get("h").online;
  const holder = place => {
    const { orchestrator } = w.state.projects.get(places[place]);
    return orchestrator === "vacant" ? null : names.find(name => ids[name] === orchestrator.session) ?? "Nobody known";
  };
  const read = ({ role, projectId, instructions }, isOver = false) => ({
    role: ROLES[role], place: some(placeOf(projectId)),
    shared: isOver ? 0 : readFrom(instructions, "Shared"),
    for_orchestrator: isOver ? 0 : readFrom(instructions, "ForOrchestrator"),
    for_workers: isOver ? 0 : readFrom(instructions, "ForWorkers"),
  });
  const textsOf = () => {
    const found = w.state.projects.get(places.Here);
    return Object.entries(FIELDS).map(([kind, field]) => [kind, readFrom(found[field], kind)]);
  };

  const input = value => {
    const texts = new Map(textsOf());
    const before = new Map([...w.state.sessions].map(([id, { assignment }]) => [id, assignment.revision]));
    w.must(value);
    sent = new Map();
    opened = new Map();
    for (const effect of w.effects) {
      if (effect.type === "assign") {
        has.set(effect.session, effect.assignment);
        sent.set(effect.session, [...sent.get(effect.session) ?? [], effect.assignment]);
      }
      if (effect.type === "host_command" && effect.command.name === "agents_wake") opened.set(effect.session, has.get(effect.session) ?? null);
    }
    // A session that takes the place of another is new, and so is all that it is told.
    for (const name of names) {
      const next = [...w.state.sessions.values()].find(({ resumedFrom }) => resumedFrom === ids[name]);
      if (next) ids[name] = next.id;
    }
    changed = textsOf().find(([kind, text]) => text !== texts.get(kind))?.[0] ?? null;
    fresh = names.filter(name => isOpen(name) && session(name).assignment.revision !== before.get(ids[name]));
    for (const { request, session: id } of w.state.pendingHostCommands.values()) {
      if (isUp()) w.must({ type: "host_result", request, session: id, result: { type: "ok" } });
    }
  };
  const command = (name, args) => input({ type: "command", command: { name, args } });

  const steps = {
    edit(kind, text) {
      if (text > last) return false;
      command("projects_update", { projectId: places.Here, [FIELDS[kind]]: written(kind, text) });
    },
    promote(name, place) {
      if (!isOpen(name) || holder(place) === name) return false;
      if (![null, place].includes(placeOf(session(name).assignment.projectId))) return false;
      command("projects_orchestrate", { projectId: places[place], session: ids[name] });
    },
    move_to(name, to) {
      const place = given(to);
      if (!isOpen(name) || placeOf(session(name).assignment.projectId) === place) return false;
      command("projects_move", { sessions: [ids[name]], projectId: place === null ? null : places[place] });
    },
    end(name) {
      if (!isOpen(name) || !isUp()) return false;
      input({ type: "event", event: w.event(ids[name], `end${++ends}`, { type: "ended", reason: "normal", stranded: false, evidence: null }) });
      has.delete(ids[name]);
    },
    resume(name) {
      if (isOpen(name) || !isUp()) return false;
      command("agents_wake", { agentId: ids[name] });
    },
    restart(name) {
      if (isOpen(name) || !isUp() || session(name).assignment.role !== "orchestrator") return false;
      input({ type: "restart", session: ids[name] });
    },
    host_goes() {
      if (!isUp()) return false;
      input({ type: "connection", host: { id: "h", online: false } });
    },
    host_comes_back() {
      if (isUp()) return false;
      input({ type: "connection", host: { id: "h", online: true } });
    },
  };

  return {
    step(action, args) {
      if (!steps[action]) throw new Error(action);
      return steps[action](...args) !== false;
    },
    snapshot() {
      const { Shared: shared, ForOrchestrator: for_orchestrator, ForWorkers: for_workers } = Object.fromEntries(textsOf());
      const option = value => some(value ? read(value) : null);
      return {
        shared, for_orchestrator, for_workers,
        holder: Object.keys(places).map(place => [place, some(holder(place))]),
        open: names.filter(isOpen), up: isUp(), fresh, changed: some(changed),
        told: names.map(name => [name, read(session(name).assignment, !isOpen(name))]),
        has: names.map(name => [name, option(has.get(ids[name]))]),
        sent: names.map(name => [name, (sent.get(ids[name]) ?? []).map(assignment => read(assignment))]),
        opened: names.map(name => [name, option(opened.get(ids[name]))]),
      };
    },
  };
}
