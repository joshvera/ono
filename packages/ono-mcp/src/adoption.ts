// Agents that a person started in a tab: which there are, and taking one over as it is.
import type { ContractError, FoundAgent } from "ono-otp/contract";
import { labelOf, readLabel } from "ono-otp/label";
import { supervisionOf } from "#src/agents";
import { invalid, ToolFailure, toToolError } from "#src/errors";
import { projectId } from "#src/projects";
import { agentId, boolean, describe, nullable, object, string } from "#src/schema";
import { signalDelivery, signals } from "#src/supervision";
import { define } from "#src/tool";
import { address, fromHarness, parseAddress, wireAgent } from "#src/wire";

// agents_update takes a blank name. Here it would hide the one that the tab has.
const names = {
  name: describe(string({ min: 1, max: 80, notBlank: true }), "Replaces the name that the tab has. The tab gets it too."),
  emoji: describe(string({ min: 1, max: 16, notBlank: true }), "Replaces the emoji that the tab's name starts with."),
};
const adoptionNames = object({}, names);

/** What is wrong with the names that `ono adopt` was given, or null. */
export function adoptionIssue(given: { name?: string; emoji?: string }): string | null {
  const issue = adoptionNames.issue(given, "");
  return issue && `${issue.path} ${issue.reason}`;
}

/** Why there was no adoption, for a person at a shell. */
export const explainAdoption = (error: ContractError): string => error.code === "already_managed"
  ? `ono has this agent already, as "${labelOf(error.session) ?? ""}".`
  : toToolError("agents_adopt", "extension", new ToolFailure({ type: "contract", error })).message;

function wireFound(host: string, { session, harness, workspace, label }: FoundAgent) {
  const { name: title, emoji: icon } = readLabel(label);
  return {
    id: address(host, session), harness: fromHarness(harness), name: title,
    ...(icon === "" ? {} : { emoji: icon }), ...(workspace === null ? {} : { workspace }),
  };
}

export const adoptionTools = [
  define({
    name: "agents_adoptable",
    description:
      "List the agents that a person started in a tab and that ono does not manage yet, by machine. They cannot be prompted or supervised until agents_adopt takes one over. A machine that is offline, or whose onod is too old, is not listed.",
    family: "extension",
    effect: "read",
    input: object({}),
    async run(account) {
      const hosts = await account.query("agents_adoptable", undefined);
      return { hosts: hosts.map(({ host, agents }) => ({ host, agents: agents.map(agent => wireFound(host, agent)) })) };
    },
  }),
  define({
    name: "agents_adopt",
    description:
      "Take over an agent from agents_adoptable as it is. Its tab stays open and nothing is typed into it. Only what it does from now on is reported. It keeps the name of its tab unless name or emoji is given. Repeating a call is safe: adopted is false if ono has the agent as asked, and already_managed shows how it differs. ono cannot close, wake or resume an adopted agent.",
    family: "extension",
    effect: "write",
    input: object({ agentId }, {
      ...names,
      projectId: describe(projectId, "Files the agent into this project, whose orchestrator then supervises it."),
      orchestrator: describe(boolean, "Give it the orchestrator role of projectId, if that is vacant. projects_orchestrate can hand over a role that is taken."),
      supervisor: describe(nullable(agentId),
        "Optional supervisor agent ID (<host>:<sessionId>). Defaults to the project's orchestrator role when projectId is set; pass null to opt out."),
      superviseOn: describe(signals, 'Optional events for the supervisor (default: ["completed", "blocked", "failed"]).'),
      superviseDelivery: describe(signalDelivery, 'Optional delivery mode for supervision signals (default: "followUp").'),
      superviseOnce: describe(boolean, "Remove after the first plain completion known not to be quiet. Blocks, failures and rests keep it."),
    }),
    async run(account, { agentId: raw, supervisor, ...rest }) {
      const { projectId: project, orchestrator = false } = rest;
      const target = parseAddress(raw);
      if (!target) throw new ToolFailure({ type: "unknownAgent", id: raw });
      if (supervisor === raw) throw invalid("supervisor", "must be a different agent");
      const isWatched = typeof supervisor === "string" || (supervisor === undefined && project !== undefined && !orchestrator);
      if (!isWatched && (rest.superviseOn ?? rest.superviseDelivery ?? rest.superviseOnce) !== undefined) {
        throw invalid("supervisor", "or a project with another orchestrator is required by superviseOn, superviseDelivery and superviseOnce");
      }
      const supervisorId = typeof supervisor === "string" ? (await account.session(supervisor)).id : supervisor;
      const { session, adopted } = await account.command("agents_adopt", {
        ...rest, host: target.host, agentId: target.id, ...(supervisorId === undefined ? {} : { supervisor: supervisorId }),
      });
      const watcher = typeof supervisorId === "string" ? { session: supervisorId }
        : isWatched && project !== undefined ? { orchestratorOf: project } : null;
      return { adopted, agent: wireAgent(session), ...(watcher && await supervisionOf(account, session.id, watcher)) };
    },
  }),
];
