import { World } from "./world.ts";

const some = value => value === null ? "None" : { Some: value };
const ROLES = { orchestrator: "Orchestrator", worker: "Worker" };
const FIELDS = { Shared: "instructions", ForOrchestrator: "orchestratorInstructions", ForWorkers: "workerInstructions" };
/** Each number is another text, and 0 is none. */
const written = (kind, text) => text === 0 ? "" : `${kind} ${text}.`;
const readFrom = (instructions, kind) => Number(new RegExp(`\\b${kind} (\\d+)\\.`).exec(instructions ?? "")?.[1] ?? 0);

/**
 * onod belongs to the driver: it keeps the last assignment that it was sent. The rest is read from ono-otp's state, and the texts of an
 * assignment from its instructions, as an agent would find them.
 */
export function roleInstructions() {
  const w = new World();
  w.online();
  const project = w.project("p");
  // Each ends and is resumed as another session.
  const ids = { First: w.open(project), Second: w.open(project) };
  const names = Object.keys(ids);
  const has = new Map();
  let fresh = [], changed = null, ends = 0;

  const session = name => w.state.sessions.get(ids[name]);
  const isOpen = name => session(name).ended === null;
  const isMember = name => session(name).assignment.projectId === project;
  const isUp = () => w.state.hosts.get("h").online;
  const holder = () => {
    const { orchestrator } = w.state.projects.get(project);
    return orchestrator === "vacant" ? null : names.find(name => ids[name] === orchestrator.session) ?? "Nobody known";
  };
  const read = ({ role, projectId, instructions }, isOver = false) => ({
    role: ROLES[role], member: projectId === project,
    shared: isOver ? 0 : readFrom(instructions, "Shared"),
    for_orchestrator: isOver ? 0 : readFrom(instructions, "ForOrchestrator"),
    for_workers: isOver ? 0 : readFrom(instructions, "ForWorkers"),
  });

  const textsOf = () => {
    const found = w.state.projects.get(project);
    return Object.entries(FIELDS).map(([kind, field]) => [kind, readFrom(found[field], kind)]);
  };
  const input = value => {
    const texts = new Map(textsOf());
    const before = new Map([...w.state.sessions].map(([id, { assignment }]) => [id, assignment.revision]));
    w.must(value);
    for (const effect of w.effects) if (effect.type === "assign") has.set(effect.session, effect.assignment);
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
  for (const id of Object.values(ids)) has.set(id, w.state.sessions.get(id).assignment);

  const steps = {
    edit(kind, text) {
      command("projects_update", { projectId: project, [FIELDS[kind]]: written(kind, text) });
    },
    promote(name) {
      if (!isOpen(name) || holder() === name) return false;
      command("projects_orchestrate", { projectId: project, session: ids[name] });
    },
    join(name) {
      if (!isOpen(name) || isMember(name)) return false;
      command("projects_move", { sessions: [ids[name]], projectId: project });
    },
    leave(name) {
      if (!isOpen(name) || !isMember(name)) return false;
      command("projects_move", { sessions: [ids[name]], projectId: null });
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
      return {
        shared, for_orchestrator, for_workers,
        holder: some(holder()), open: names.filter(isOpen), up: isUp(), fresh, changed: some(changed),
        told: names.map(name => [name, read(session(name).assignment, !isOpen(name))]),
        has: names.map(name => [name, some(has.has(ids[name]) ? read(has.get(ids[name])) : null)]),
      };
    },
  };
}
