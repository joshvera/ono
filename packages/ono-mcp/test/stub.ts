// An in-memory ono-otp. It keeps enough state to refuse what the real one refuses.
import { project, projects } from "ono-otp/queries";
import type {
  Adoptable, Commands, ContractError, HistoryPage, Host, Otp, Project, Queries, Result, Session, State, Submission, Supervision,
} from "ono-otp/contract";

type Handlers<T extends Record<keyof T, { args: unknown; value: unknown }>> = {
  [K in keyof T]: (args: T[K]["args"]) => Result<T[K]["value"]>;
};

const ok = <T>(value: T): Result<T> => ({ ok: true, value });
const no = (error: ContractError): { ok: false; error: ContractError } => ({ ok: false, error });
type Resource = Extract<ContractError, { code: "not_found" }>["resource"];
const missing = (resource: Resource, id: string) => no({ code: "not_found", resource, id });

export function session(fields: Partial<Session> & { id: string }): Session {
  return {
    createdAt: 1, host: "mac", name: fields.id, emoji: "", harness: "claude", workspace: "/work", resumedFrom: null,
    requested: { model: null, effort: null }, renamesTaken: 0, adoption: null,
    assignment: { role: "worker", projectId: null, projectName: null, instructions: "", revision: 0 },
    placement: null, sequence: 1, ready: true, activeTurn: null, awaitingSubagents: new Map(), blocks: new Map(),
    ended: null, archived: false, ...fields,
  };
}

export class Stub implements Otp {
  hosts: Host[] = [{ id: "mac", online: true }, { id: "linux", online: false }];
  projects = new Map<string, Project>();
  sessions = new Map<string, Session>();
  supervisions = new Map<string, Supervision>();
  submissions = new Map<string, Submission>();
  found: Adoptable[] = [];
  history: HistoryPage = { items: [], cursor: null, partial: false };
  usage = new Map<string, number>();
  timers = new Map<string, State["timers"] extends ReadonlyMap<string, infer T> ? T : never>();
  readonly mailbox: State["mailbox"] = [];
  readonly inFlight: State["inFlight"] = [];
  readonly unresolved: State["unresolved"] = [];
  revision = 0;
  mailboxLimit = 32;
  pageSize = 100;
  readonly calls: { name: string; args: unknown }[] = [];
  // Consulted before the handler, to refuse one call or to throw as a lost connection does.
  intercept: (name: string, args: unknown) => ContractError | null = () => null;
  readonly #created = new Map<string, string>();
  #next = 1;

  async query<K extends keyof Queries>(name: K, args: Queries[K]["args"]): Promise<Result<Queries[K]["value"]>> {
    this.calls.push({ name, args });
    const error = this.intercept(name, args);
    return error ? no(error) : this.#queries[name](args);
  }

  async command<K extends keyof Commands>(name: K, args: Commands[K]["args"]): Promise<Result<Commands[K]["value"]>> {
    this.calls.push({ name, args });
    const error = this.intercept(name, args);
    return error ? no(error) : this.#commands[name](args);
  }

  add(fields: Partial<Session> & { id: string }, projectId?: string): Session {
    const added = session(fields);
    this.sessions.set(added.id, added);
    return projectId === undefined ? added : this.#file(added, projectId);
  }

  project(fields: Partial<Project> & { id: string }): Project {
    const project: Project = {
      name: fields.id, instructions: "", placement: null, harness: null, archived: false, pinned: false,
      icon: "folder", orchestrator: "vacant", vacancyReason: null, ...fields,
    };
    this.projects.set(project.id, project);
    return project;
  }

  #file(found: Session, projectId: string | null): Session {
    const project = projectId === null ? undefined : this.projects.get(projectId);
    const filed: Session = {
      ...found, assignment: { ...found.assignment, projectId, projectName: project?.name ?? null },
    };
    this.sessions.set(filed.id, filed);
    return filed;
  }

  #stale(revision: number | undefined) {
    return revision !== undefined && revision !== this.revision
      ? no({ code: "revision_conflict", current: this.revision }) : null;
  }

  #update(id: string, change: Partial<Session>): Result<Session> {
    const found = this.sessions.get(id);
    if (!found) return missing("session", id);
    const updated = { ...found, ...change };
    this.sessions.set(id, updated);
    return ok(updated);
  }

  readonly #queries: Handlers<Queries> = {
    hosts_list: () => ok(this.hosts),
    projects_list: args => ok(projects(this, args)),
    projects_get: args => project(this, args),
    projects_usage: ({ projectId, sessions }) => {
      const members = [...this.sessions.values()].filter((one) => one.assignment.projectId === projectId);
      return ok(members.filter(({ id }) => !sessions || sessions.includes(id))
        .map(({ id }) => ({ session: id, tokens: this.usage.get(id) ?? 0 })));
    },
    agents_list: ({ projectId, status, cursor, limit = 50 }) => {
      const all = [...this.sessions.values()].filter((one) =>
        (projectId === undefined || one.assignment.projectId === projectId)
        && (!one.archived || status?.includes("archived")));
      const start = Number(cursor ?? 0);
      const end = start + Math.min(limit, this.pageSize);
      return ok({ items: all.slice(start, end), cursor: end < all.length ? String(end) : null });
    },
    agents_get: ({ agentId }) => {
      const found = this.sessions.get(agentId);
      return found ? ok(found) : missing("session", agentId);
    },
    agents_adoptable: () => ok(this.found),
    agents_history: () => ok(this.history),
    agents_models: () => ok([{ id: "opus", provider: "anthropic" }]),
    agents_submission: ({ agentId, submissionId }) => {
      const found = this.submissions.get(JSON.stringify([agentId, submissionId]));
      return found ? ok(found) : missing("submission", submissionId);
    },
    agents_supervisions: ({ supervisor, worker }) => ok([...this.supervisions.values()].filter((one) =>
      (worker === undefined || one.worker === worker)
      && (supervisor === undefined || ("session" in one.target && one.target.session === supervisor)))),
  };

  readonly #commands: Handlers<Commands> = {
    projects_create: ({ revision, sessions = [], ...fields }) => {
      const stale = this.#stale(revision);
      if (stale) return stale;
      this.revision += 1;
      const project = this.project({ id: `project-${this.#next++}`, ...fields });
      for (const id of sessions) this.#file(session({ ...this.sessions.get(id), id }), project.id);
      return ok(project);
    },
    projects_update: ({ revision, projectId, ...fields }) => {
      const stale = this.#stale(revision);
      if (stale) return stale;
      const found = this.projects.get(projectId);
      if (!found) return missing("project", projectId);
      this.revision += 1;
      return ok(this.project({ ...found, ...fields }));
    },
    projects_move: ({ revision, projectId, sessions }) => {
      const stale = this.#stale(revision);
      if (stale) return stale;
      if (projectId !== null && !this.projects.has(projectId)) return missing("project", projectId);
      this.revision += 1;
      return ok(sessions.map((id) => this.#file(session({ ...this.sessions.get(id), id }), projectId)));
    },
    projects_orchestrate: ({ projectId, session: id }) => {
      const found = this.projects.get(projectId);
      return found ? ok(this.project({ ...found, orchestrator: { session: id } })) : missing("project", projectId);
    },
    agents_create: ({ idempotencyKey, projectId, supervisor, superviseOn, ...args }) => {
      const replay = this.sessions.get(this.#created.get(idempotencyKey) ?? "");
      if (replay) return ok({ session: replay, created: false });
      const id = `new-${this.#next++}`;
      this.#created.set(idempotencyKey, id);
      const target = typeof supervisor === "string" ? { session: supervisor }
        : supervisor === undefined && projectId !== undefined ? { orchestratorOf: projectId } : null;
      if (target) this.supervisions.set(`sup-${id}`, { createdAt: 1, updatedAt: 1, id: `sup-${id}`, worker: id, target, ...(superviseOn ? { on: superviseOn } : {}) });
      return ok({ created: true, session: this.add({
        id, name: args.name ?? id, emoji: args.emoji ?? "", harness: args.harness ?? "claude",
        workspace: args.workspace ?? "/home", ready: false, sequence: 0,
        requested: { model: args.model ?? null, effort: args.effort ?? null },
      }, projectId) });
    },
    agents_adopt: ({ agentId, host, name, emoji, projectId, orchestrator, supervisor }) => {
      const known = this.sessions.get(agentId);
      if (known) return name === undefined || name === known.name ? ok({ session: known, adopted: false }) : no({ code: "already_managed", session: known });
      const found = this.found.find((one) => one.host === host)?.agents.find(({ session }) => session === agentId);
      if (!found) return missing("session", agentId);
      const target = typeof supervisor === "string" ? { session: supervisor }
        : supervisor === undefined && projectId !== undefined && !orchestrator ? { orchestratorOf: projectId } : null;
      if (target) this.supervisions.set(`sup-${agentId}`, { createdAt: 1, updatedAt: 1, id: `sup-${agentId}`, worker: agentId, target });
      return ok({ adopted: true, session: this.add({
        id: agentId, host, name: name ?? found.label ?? "", emoji: emoji ?? "", harness: found.harness,
        workspace: found.workspace ?? `file://${host}/`, sequence: 0, ready: false, adoption: "done",
      }, projectId) });
    },
    projects_timer_set: ({ projectId, name, minutes, note }) => {
      if (!this.projects.has(projectId)) return missing("project", projectId);
      const timer = { name, note, dueAt: minutes * 60_000 };
      const replaced = this.timers.has(name);
      this.timers.set(name, { ...timer, id: name, projectId, setAt: 0 });
      return ok({ timer, replaced });
    },
    projects_timer_cancel: ({ projectId, name }) => {
      if (!this.projects.has(projectId)) return missing("project", projectId);
      return ok({ status: this.timers.delete(name) ? "cancelled" : "not_found" });
    },
    agents_update: ({ agentId, ...fields }) => this.#update(agentId, fields),
    agents_configure: ({ agentId }) => this.#update(agentId, {}),
    agents_wake: ({ agentId }) => {
      const old = this.sessions.get(agentId);
      if (!old) return missing("session", agentId);
      return ok(this.add({ ...old, id: `new-${this.#next++}`, resumedFrom: agentId, ended: null, ready: false, sequence: 0 }));
    },
    agents_prompt: ({ agentId, requestId, delivery }) => {
      const found = this.sessions.get(agentId);
      if (!found) return missing("session", agentId);
      const key = JSON.stringify([agentId, requestId]);
      const replay = this.submissions.get(key);
      const waitsBehind = (submission: Submission) => {
        const ahead = [...this.submissions.values()].filter(({ status }) => status === "queued").indexOf(submission);
        return found.activeTurn === null || ahead < 0 ? null : { turn: found.activeTurn, ahead };
      };
      if (replay) return ok({ submission: replay, duplicate: true, waitsBehind: waitsBehind(replay) });
      const meta = { id: requestId, agentId, requestId, delivery: delivery ?? "followUp", createdAt: 1, updatedAt: 1 };
      if (delivery === "turn" && !found.ready) {
        return ok({ duplicate: false, submission: { ...meta, status: "busy", state: "working" }, waitsBehind: null });
      }
      const queued = [...this.submissions.values()].filter(({ status }) => status === "queued").length;
      if (queued >= this.mailboxLimit) return no({ code: "mailbox_full", target: { session: agentId } });
      const submission: Submission = { ...meta, status: "queued" };
      this.submissions.set(key, submission);
      return ok({ submission, duplicate: false, waitsBehind: waitsBehind(submission) });
    },
    agents_cancel: ({ agentId, submissionId }) => {
      const turn = this.sessions.get(agentId)?.activeTurn;
      if (submissionId === undefined) {
        return ok({ status: "stop", stop: { session: agentId, turn: turn ?? "none" }, result: turn ? "sent" : "already_over" });
      }
      const found = this.submissions.get(JSON.stringify([agentId, submissionId]));
      if (!found) return missing("submission", submissionId);
      if (found.status === "unconfirmed") return ok({ status: "unconfirmed" });
      if (found.status === "delivered") {
        return found.turn === null ? ok({ status: "not_linked" })
          : ok({ status: "stop", stop: { session: agentId, turn: found.turn }, result: "sent" });
      }
      this.submissions.set(JSON.stringify([agentId, submissionId]), { ...found, status: "cancelled" });
      return ok({ status: "cancelled" });
    },
    agents_delete: ({ agentId, mode }) => {
      const held = [...this.projects.values()].some(({ orchestrator }) =>
        orchestrator !== "vacant" && orchestrator.session === agentId);
      if (held) return no({ code: "orchestrator_protected", session: agentId });
      if (mode === "erase") this.sessions.delete(agentId);
      else this.#update(agentId, { archived: true });
      return ok(undefined);
    },
    agents_supervise: ({ supervisor, ...rest }) => {
      const link: Supervision = { createdAt: 1, updatedAt: 1, id: `sup-${this.#next++}`, target: { session: supervisor }, ...rest };
      this.supervisions.set(link.id, link);
      return ok({ supervision: link, created: true });
    },
    agents_unsupervise: ({ supervisionId, supervisor, worker }) => {
      const link = [...this.supervisions.values()].find((one) => supervisionId === undefined
        ? one.worker === worker && "session" in one.target && one.target.session === supervisor
        : one.id === supervisionId);
      return ok({ removed: link !== undefined && this.supervisions.delete(link.id) });
    },
    elicitation_create: ({ mode }) => ok(mode === "url" ? { action: "decline" } : { action: "accept", content: { yes: true } }),
  };
}
