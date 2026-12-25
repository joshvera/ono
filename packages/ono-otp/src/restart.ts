// `ono restart` (RFD 0010). onod closes the tab, and this puts the conversation and the role back in one step.
import type { RestartAnswer, State } from "./contract";
import { wake } from "#otp/agents";
import { invalid, notFound, sameTarget, type Draft, type Refusal } from "#otp/draft";
import { promote, unsupervise } from "#otp/roles";

const holderOf = (state: State, project: string | null) => {
  const orchestrator = project === null ? "vacant" : state.projects.get(project)?.orchestrator ?? "vacant";
  return orchestrator === "vacant" ? null : orchestrator.session;
};

/** Where the role is, and why this session cannot be restarted. It changes nothing. */
export function restartable(state: State, id: string): RestartAnswer {
  const session = state.sessions.get(id);
  if (!session) return { successor: null, role: "unknown", error: "There is no such session." };
  const { projectId } = session.assignment;
  const holder = holderOf(state, projectId);
  const role = holder === id ? "same" as const : holder === null ? "vacant" as const : "other" as const;
  const project = projectId === null ? undefined : state.projects.get(projectId);
  const beside = session.placement?.splitWith;
  const error = role !== "same" ? "It is not the orchestrator of its project."
    : !project || project.archived ? "Its project is archived or gone."
    : session.ended ? "It has ended."
    : session.adoption !== null ? "A person started this agent, so ono does not know how to resume it."
    // Ending a session gives such an attempt up and sends the prompt again, which only a person may decide.
    // Mail from before it had the role names the session, and would be cancelled with it.
    : [...state.mailbox, ...state.inFlight.map(({ mail }) => mail)].some(({ source, target }) =>
      source.type === "prompt" && "session" in target && target.session === id) ? "A prompt for this session alone is on its way to it."
    : state.unresolved.some(({ key }) => key.session === id) ? "A prompt to it waits for a person's decision: see `ono settle`."
    : beside !== undefined && state.sessions.get(beside)?.ended !== null ? "Its tab was beside one that is gone, so it cannot be opened there again."
    : null;
  return { successor: null, role, error };
}

/** The open session that resumes this one. */
const successorOf = (state: State, id: string) =>
  [...state.sessions.values()].find(({ resumedFrom, ended }) => resumedFrom === id && !ended);

/** After an answer: how the step that restored it came out. */
export function restored(state: State, id: string): RestartAnswer {
  const successor = successorOf(state, id)?.id ?? null;
  const project = state.sessions.get(id)?.assignment.projectId ?? null;
  const holder = holderOf(state, project);
  const answer = (role: RestartAnswer["role"], error: string | null) => ({ successor, role, error });
  if (successor === null) return answer(holder === null ? "vacant" : "other", "The conversation was not opened again.");
  if (holder === successor) return answer("new", null);
  return holder === null
    ? answer("vacant", "Its project is archived or gone, so it was reopened as a worker.")
    : answer("other", "Another session has the role now, so it was reopened as a worker.");
}

/**
 * Wakes the conversation of an orchestrator that has ended, unless somebody has already, and gives the role to the
 * session that resumes it if nobody has it. It is all one step. Asking again changes nothing.
 */
export function restart(draft: Draft, id: string): Refusal {
  const old = draft.next.sessions.get(id);
  if (!old) return notFound("session", id);
  if (!old.ended || old.assignment.role !== "orchestrator") {
    return invalid("session", "Only an orchestrator that has ended can be restored.");
  }
  if (!successorOf(draft.next, id)) {
    const refusal = wake(draft, { name: "agents_wake", args: { agentId: id } });
    if (refusal) return refusal;
  }
  const successor = successorOf(draft.next, id);
  const { projectId } = old.assignment;
  const project = projectId === null ? undefined : draft.next.projects.get(projectId);
  if (!successor || successor.assignment.projectId !== projectId || successor.archived) return undefined;
  if (!project || project.archived || holderOf(draft.next, project.id) !== null) return undefined;
  // A wake supervises for the role, which this session is about to hold itself.
  const role = { orchestratorOf: project.id };
  unsupervise(draft, ({ worker, target }) => worker === successor.id && sameTarget(target, role));
  promote(draft, project.id, successor.id);
  draft.next.revision += 1;
  return undefined;
}
