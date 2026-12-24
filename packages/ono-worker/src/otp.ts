// ono-otp's query and command interface over one account. Commands that a host has to carry out wait
// for its answer, for a while. The state keeps what was asked, so giving up waiting loses nothing.
import type {
  Command, Commands, ContractError, HistoryPage, HostResult, Otp, Project, Queries, Result, State, Stop, Submission,
} from "ono-otp/contract";
import * as queries from "ono-otp/queries";
import type { Applied, Machine } from "#worker/machine";
import type { Answer } from "#worker/protocol";

type Handlers<T extends Record<keyof T, { args: unknown; value: unknown }>> = {
  [K in keyof T]: (args: T[K]["args"]) => Result<T[K]["value"]> | Promise<Result<T[K]["value"]>>;
};

// onod answers a first paste with Busy(typing), and ono-otp asks again after 11 seconds.
const TURN_WAIT_MS = 15_000;
const HOST_WAIT_MS = 30_000;
const STOP_WAIT_MS = 10_000;

const ok = <T>(value: T): Result<T> => ({ ok: true, value });
const no = (error: ContractError): { ok: false; error: ContractError } => ({ ok: false, error });
const unsupported = (what: string) => no({ code: "unsupported", reason: `ono-worker does not have ${what} yet.` });

type Deps = {
  machine: Machine;
  run: (command: Command) => Result<Applied>;
  ask: (command: Extract<Command, { name: "elicitation_create" }>) => Promise<Result<Answer>>;
  /** For whoever is calling. */
  history: (args: Queries["agents_history"]["args"]) => Promise<Result<HistoryPage>>;
};

export class AccountOtp implements Otp {
  readonly #machine: Machine;
  readonly #run: Deps["run"];
  readonly #ask: Deps["ask"];
  readonly #history: Deps["history"];

  constructor({ machine, run, ask, history }: Deps) {
    this.#machine = machine;
    this.#run = run;
    this.#ask = ask;
    this.#history = history;
  }

  async query<K extends keyof Queries>(name: K, args: Queries[K]["args"]): Promise<Result<Queries[K]["value"]>> {
    return this.#queries[name](args);
  }

  async command<K extends keyof Commands>(name: K, args: Commands[K]["args"]): Promise<Result<Commands[K]["value"]>> {
    return this.#commands[name](args);
  }

  get #state(): State {
    return this.#machine.state;
  }

  readonly #queries: Handlers<Queries> = {
    hosts_list: () => ok([...this.#state.hosts.values()]),
    projects_list: args => ok(queries.projects(this.#state, args)),
    projects_get: args => queries.project(this.#state, args),
    agents_list: args => queries.agents(this.#state, args),
    agents_get: ({ agentId }) => this.#session(agentId),
    agents_submission: async ({ agentId, submissionId, waitMs = 0 }) => {
      const result = await this.#submission(agentId, submissionId, waitMs);
      if (!result.ok) return result;
      const s = result.value;
      if (s.status !== "delivered" || !s.turn || !s.outcome) return result;
      const record = this.#machine.issue(s.key.session, s.turn, s.requestId, s.outcome);
      return record ? ok({ ...s, record }) : result;
    },
    agents_supervisions: args => ok(queries.supervisions(this.#state, args)),
    agents_adoptable: () => ok(queries.adoptable(this.#state)),
    agents_history: args => this.#history(args),
    projects_usage: () => unsupported("token usage"),
    agents_models: () => unsupported("a way to ask a host for its models"),
  };

  readonly #commands: Handlers<Commands> = {
    projects_create: args => {
      const applied = this.#run({ name: "projects_create", args });
      if (!applied.ok) return applied;
      const { before, state } = applied.value;
      return found([...state.projects.values()].find(({ id }) => !before.projects.has(id)), "project", args.name);
    },
    projects_update: args => this.#project(this.#run({ name: "projects_update", args }), args.projectId),
    projects_orchestrate: args => this.#project(this.#run({ name: "projects_orchestrate", args }), args.projectId),
    projects_move: args => {
      const applied = this.#run({ name: "projects_move", args });
      if (!applied.ok) return applied;
      return ok(args.sessions.flatMap(id => applied.value.state.sessions.get(id) ?? []));
    },
    projects_timer_set: args => {
      const applied = this.#run({ name: "projects_timer_set", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      return response && "timer" in response ? ok(response) : no({ code: "unavailable", reason: "The timer was not stored." });
    },
    projects_timer_cancel: args => {
      const applied = this.#run({ name: "projects_timer_cancel", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      return response && "status" in response ? ok(response) : no({ code: "unavailable", reason: "The timer was not looked at." });
    },

    agents_create: async args => {
      const applied = this.#run({ name: "agents_create", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      if (!response || !("session" in response) || !("created" in response)) return no({ code: "unavailable", reason: "No session was created." });
      const failed = await this.#hostAnswer(response.session.id, "agents_create");
      if (failed) return failed;
      return ok({ ...response, session: this.#state.sessions.get(response.session.id) ?? response.session });
    },
    agents_adopt: async args => {
      const applied = this.#run({ name: "agents_adopt", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      if (!response || !("adopted" in response)) return no({ code: "unavailable", reason: "Nothing was adopted." });
      const failed = await this.#hostAnswer(args.agentId, "agents_adopt");
      if (failed) return failed;
      const session = this.#session(args.agentId);
      return session.ok ? ok({ ...response, session: session.value }) : session;
    },
    agents_wake: async args => {
      const applied = this.#run({ name: "agents_wake", args });
      if (!applied.ok) return applied;
      // Awake already, or opened again by an earlier call: then that session is the answer.
      const open = [...applied.value.state.sessions.values()]
        .find(({ resumedFrom, ended }) => resumedFrom === args.agentId && !ended);
      const id = applied.value.before.sessions.get(args.agentId)?.ended ? open?.id ?? args.agentId : args.agentId;
      return await this.#hostAnswer(id, "agents_wake") ?? this.#session(id);
    },
    agents_update: args => {
      const applied = this.#run({ name: "agents_update", args });
      return applied.ok ? this.#session(args.agentId) : applied;
    },
    agents_configure: async args => {
      const applied = this.#run({ name: "agents_configure", args });
      if (!applied.ok) return applied;
      return await this.#hostAnswer(args.agentId, "agents_configure") ?? this.#session(args.agentId);
    },
    agents_delete: async args => {
      const applied = this.#run({ name: "agents_delete", args });
      if (!applied.ok) return applied;
      return await this.#hostAnswer(args.agentId, "agents_delete") ?? ok(undefined);
    },

    agents_prompt: async args => {
      const applied = this.#run({ name: "agents_prompt", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      if (!response || !("submission" in response)) return no({ code: "unavailable", reason: "The prompt was not stored." });
      if (args.delivery !== "turn" || response.submission.status !== "queued") return ok(response);
      // Delivered now or refused as busy. The host says which.
      const settled = await this.#machine.until(() => {
        const now = queries.submission(this.#state, args.agentId, args.requestId);
        return now.ok && now.value.status !== "queued" ? now.value : undefined;
      }, TURN_WAIT_MS);
      return ok({ ...response, submission: settled ?? response.submission });
    },
    agents_cancel: async args => {
      const applied = this.#run({ name: "agents_cancel", args });
      if (!applied.ok) return applied;
      const { state } = applied.value;
      const known = queries.cancelled(state, args.agentId, args.submissionId);
      if (known) return known;
      const stop = stopFor(state, args);
      if (!stop) return ok({ status: "not_linked" });
      const result = await this.#machine.until(() => {
        const entry = this.#state.stops.find(other => sameStop(other.stop, stop));
        // Stops are forgotten with their session.
        return entry ? entry.result ?? undefined : "already_over";
      }, STOP_WAIT_MS);
      // No answer yet, so Esc may have been pressed. ono-otp keeps the stop and asks again after a reconnect.
      return ok({ status: "stop", stop, result: result ?? "uncertain" });
    },

    agents_supervise: args => {
      const applied = this.#run({ name: "agents_supervise", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      return response && "supervision" in response ? ok(response)
        : no({ code: "unavailable", reason: "The supervision was not stored." });
    },
    agents_unsupervise: args => {
      const applied = this.#run({ name: "agents_unsupervise", args });
      if (!applied.ok) return applied;
      const { response } = applied.value;
      return ok({ removed: response !== undefined && "removed" in response && response.removed });
    },
    elicitation_create: args => this.#ask({ name: "elicitation_create", args }),
  };

  #session(id: string) {
    return found(this.#state.sessions.get(id), "session", id);
  }

  #project(applied: Result<Applied>, id: string): Result<Project> {
    return applied.ok ? found(applied.value.state.projects.get(id), "project", id) : applied;
  }

  /** Waits for the host_result of a command just sent. Only a failure is returned. */
  async #hostAnswer(session: string, name: Command["name"]): Promise<{ ok: false; error: ContractError } | null> {
    const pending = [...this.#state.pendingHostCommands.values()]
      .findLast(other => other.session === session && other.command.name === name && !other.confirmed);
    if (!pending) return null;
    const result = await this.#machine.until<HostResult>(
      // ono-otp ignores an answer that names another session, so it must not count here either.
      input => {
        if (input.type === "host_result" && input.request === pending.request && input.session === session) return input.result;
        // Only an adoption is given up without an answer.
        return this.#state.pendingHostCommands.has(pending.request) ? undefined
          : { type: "failed", reason: "The machine is connected with an ono that is too old to adopt an agent. Update it there." };
      }, HOST_WAIT_MS);
    return result?.type === "failed" ? no({ code: "unavailable", reason: result.reason }) : null;
  }

  /** Returns early when anything about the submission changes, or at once if nothing more will. */
  async #submission(agentId: string, id: string, waitMs: number): Promise<Result<Submission>> {
    const first = queries.submission(this.#state, agentId, id);
    if (!first.ok || waitMs === 0 || isSettled(first.value)) return first;
    const seen = progress(first.value);
    const changed = await this.#machine.until(() => {
      const now = queries.submission(this.#state, agentId, id);
      return !now.ok || progress(now.value) !== seen ? now : undefined;
    }, waitMs);
    return changed ?? queries.submission(this.#state, agentId, id);
  }
}

function found<T>(value: T | undefined, resource: "project" | "session", id: string): Result<T> {
  return value === undefined ? no({ code: "not_found", resource, id }) : ok(value);
}

const sameStop = (a: Stop, b: Stop) => a.session === b.session && a.turn === b.turn;

/** The stop an agents_cancel just asked for. */
function stopFor(state: State, { agentId, submissionId }: Commands["agents_cancel"]["args"]): Stop | null {
  if (submissionId === undefined) {
    const turn = state.sessions.get(agentId)?.activeTurn ?? null;
    return turn === null ? null : { session: agentId, turn };
  }
  const submission = queries.submission(state, agentId, submissionId);
  if (!submission.ok || submission.value.status !== "delivered" || submission.value.turn === null) return null;
  return { session: submission.value.key.session, turn: submission.value.turn };
}

const isSettled = (submission: Submission) => submission.status === "cancelled" || submission.status === "busy"
  || (submission.status === "delivered" && submission.outcome !== null);

const progress = (submission: Submission) => submission.status === "delivered"
  ? `delivered ${submission.turn} ${submission.outcome}` : submission.status;
