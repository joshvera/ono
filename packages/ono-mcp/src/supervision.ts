import type { Signal, Supervision } from "ono-otp/contract";
import type { Account } from "#src/account";
import { invalid, ToolFailure } from "#src/errors";
import { agentId, array, boolean, describe, id, object, oneOf } from "#src/schema";
import { define } from "#src/tool";
import { address } from "#src/wire";

const SIGNALS = ["completed", "blocked", "failed", "silent"] as const satisfies readonly Signal[];
/** For the descriptions of the tools that take them. */
export const SIGNALS_NOTE = '(default: ["completed", "blocked", "failed", "silent"]). silent: the worker is in a turn and nothing was heard of it for long, 30 minutes unless its project says otherwise, or it has been busy for 3 hours (or for that limit, if it is longer). That can be a long job, a hang or a loop.';
export const signals = array(oneOf(SIGNALS), 1);
export const signalDelivery = oneOf(["followUp", "steer"]);

async function sessionAddress(account: Account, session: string): Promise<string> {
  try {
    const found = await account.query("agents_get", { agentId: session });
    return address(found.host, found.id);
  } catch (error) {
    // An erased session has no host left to name. Any other failure must not pass for one.
    if (error instanceof ToolFailure && isUnknown(error, "session")) return session;
    throw error;
  }
}

async function supervisorOf(account: Account, { target }: Supervision): Promise<string> {
  if ("session" in target) return sessionAddress(account, target.session);
  const { project: { orchestrator } } = await account.query("projects_get", { projectId: target.orchestratorOf });
  return orchestrator === "vacant" ? "vacant" : sessionAddress(account, orchestrator.session);
}

export async function wireSupervision(account: Account, supervision: Supervision) {
  const [supervisor, worker] = await Promise.all([
    supervisorOf(account, supervision), sessionAddress(account, supervision.worker),
  ]);
  return {
    id: supervision.id, createdAt: supervision.createdAt, updatedAt: supervision.updatedAt,
    supervisor,
    worker,
    on: supervision.on ?? SIGNALS,
    delivery: supervision.delivery ?? "followUp",
    once: supervision.once ?? false,
  };
}

type Pair = { supervisor?: string; worker?: string };

// Axo answers an unknown agent in a filter with "none", not with an error.
async function resolvePair(account: Account, { supervisor, worker }: Pair): Promise<Pair | null> {
  try {
    const [from, to] = await Promise.all([
      supervisor === undefined ? undefined : account.session(supervisor),
      worker === undefined ? undefined : account.session(worker),
    ]);
    return { ...(from ? { supervisor: from.id } : {}), ...(to ? { worker: to.id } : {}) };
  } catch (error) {
    if (error instanceof ToolFailure && isUnknown(error, "session")) return null;
    throw error;
  }
}

function isUnknown({ reason }: ToolFailure, resource: "session" | "supervision"): boolean {
  if (reason.type === "unknownAgent") return resource === "session";
  return reason.type === "contract" && reason.error.code === "not_found" && reason.error.resource === resource;
}

const supervisor = describe(agentId, "Supervisor agent ID (<host>:<sessionId>).");
const worker = describe(agentId, "Worker agent ID (<host>:<sessionId>).");

export const supervisionTools = [
  define({
    name: "agents_supervise",
    description:
      "Register or update a durable supervision link so a supervisor agent (<host>:<sessionId>) receives signals when a worker agent completes, gets blocked waiting for input, fails, or has been silent for long.",
    family: "agents",
    effect: "write",
    input: object({ supervisor, worker }, {
      on: describe(signals, `Events to deliver ${SIGNALS_NOTE}`),
      delivery: describe(signalDelivery, 'Delivery mode for signals (default: "followUp").'),
      once: describe(boolean, "Remove after the first plain completion known not to be quiet. Blocks, failures, rests and silence keep it. If `on` omits completed, it lasts until the worker's session ends."),
    }),
    async run(account, args) {
      const [from, to] = await Promise.all([account.session(args.supervisor), account.session(args.worker)]);
      if (from.id === to.id) throw invalid("worker", "must be a different agent from supervisor");
      const { supervision, created } = await account.command("agents_supervise", {
        ...args, supervisor: from.id, worker: to.id,
      });
      return {
        created,
        supervision: {
          id: supervision.id, createdAt: supervision.createdAt, updatedAt: supervision.updatedAt,
          supervisor: address(from.host, from.id),
          worker: address(to.host, to.id),
          on: supervision.on ?? SIGNALS,
          delivery: supervision.delivery ?? "followUp",
          once: supervision.once ?? false,
        },
      };
    },
  }),
  define({
    name: "agents_unsupervise",
    description: "Remove a supervision link by supervisionId or by (supervisor, worker) agent ID pair.",
    family: "agents",
    effect: "write",
    input: object({}, {
      supervisionId: describe(id, "Supervision ID returned by agents_supervise or agents_create."), supervisor, worker,
    }),
    async run(account, { supervisionId, ...pair }) {
      if (supervisionId === undefined && (pair.supervisor === undefined || pair.worker === undefined)) {
        throw invalid("supervisionId", "is required unless both supervisor and worker are given");
      }
      const resolved = await resolvePair(account, pair);
      if (!resolved) return { removed: false };
      const chosen = supervisionId === undefined ? {} : { supervisionId };
      try {
        const { removed } = await account.command("agents_unsupervise", { ...resolved, ...chosen });
        return removed ? { removed, ...chosen } : { removed };
      } catch (error) {
        if (error instanceof ToolFailure && isUnknown(error, "supervision")) return { removed: false };
        throw error;
      }
    },
  }),
  define({
    name: "agents_supervisions",
    description: "Inspect active supervision links across the account, optionally filtered by supervisor and/or worker.",
    family: "agents",
    effect: "read",
    input: object({}, { supervisor, worker }),
    async run(account, args) {
      const resolved = await resolvePair(account, args);
      if (!resolved) return { supervisions: [] };
      const found = await account.query("agents_supervisions", resolved);
      return { supervisions: await Promise.all(found.map((one) => wireSupervision(account, one))) };
    },
  }),
];
