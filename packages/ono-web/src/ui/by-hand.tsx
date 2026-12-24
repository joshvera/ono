// Agents that a person started in a tab. Adopting one puts it under ono as it is.
import { useState } from "react";
import type { FormEvent } from "react";
import type { AdoptableView } from "ono-worker/view";
import { useLive } from "#ui/live";
import { folder, Row } from "#ui/parts";
import type { Outcome } from "#web/api";
import { shownProjects } from "#web/attention";
import { HARNESS } from "#web/labels";

export function ByHand() {
  const { view: { adoptable } } = useLive();
  if (adoptable.length === 0) return null;
  return (
    <section aria-label="Started by hand">
      <h2>Started by hand</h2>
      <ul className="rows">{adoptable.map(agent => <Adoptable key={agent.agentId} agent={agent} />)}</ul>
    </section>
  );
}

function Adoptable({ agent }: { agent: AdoptableView }) {
  const { isLive } = useLive();
  const [isOpen, setOpen] = useState(false);
  const { name, emoji, harness, host, workspace } = agent;
  const title = `${emoji} ${name}`.trim() || "Unnamed tab";
  return (
    <Row label={title}>
      <div className="line">
        <strong>{title}</strong>
        <span className="where">{HARNESS[harness]} on {host}{workspace !== null && `, ${folder({ workspace, host })}`}</span>
      </div>
      {isOpen ? <AdoptForm agent={agent} onCancel={() => setOpen(false)} /> : (
        <div className="buttons">
          <button disabled={!isLive} data-key="a" aria-keyshortcuts="a" onClick={() => setOpen(true)}>
            Adopt<kbd aria-hidden="true">a</kbd>
          </button>
        </div>
      )}
    </Row>
  );
}

type State = "open" | "sending" | "sent" | Exclude<Outcome, { type: "done" }>;

/** The row goes away once the worker's next view has the agent as a session. */
function AdoptForm({ agent: { agentId, name }, onCancel }: { agent: AdoptableView; onCancel: () => void }) {
  const { view, api, isLive } = useLive();
  const [state, setState] = useState<State>("open");
  const [chosen, setChosen] = useState("");
  const projects = shownProjects(view);
  const project = projects.find(({ id }) => id === chosen);
  const isVacant = project?.orchestrator === null;

  const adopt = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const data = new FormData(event.currentTarget);
    const given = String(data.get("name")).trim();
    setState("sending");
    const outcome = await api.adopt({
      agentId,
      // A name that nobody touched is the tab's, and stays so if the tab is renamed meanwhile.
      ...(given !== "" && given !== name && { name: given }),
      ...(project && { projectId: project.id }),
      ...(isVacant && data.has("orchestrator") && { orchestrator: true }),
    });
    setState(outcome.type === "done" ? "sent" : outcome);
  };

  if (state === "sending" || state === "sent") return <p role="status">{state === "sent" ? "Adopted." : "Adopting…"}</p>;
  return (
    <form className="asking" onSubmit={event => void adopt(event)}>
      <p>The tab stays as it is, and nothing is typed into it. ono reports what the agent does from now on.</p>
      <label>Name<input name="name" type="text" maxLength={80} defaultValue={name} autoFocus /></label>
      <label>Project
        <select name="project" value={chosen} onChange={event => setChosen(event.currentTarget.value)}>
          <option value="">None</option>
          {projects.map(({ id, name }) => <option key={id} value={id}>{name}</option>)}
        </select>
      </label>
      {isVacant && <label className="check"><input type="checkbox" name="orchestrator" />Make it the orchestrator, which this project lacks</label>}
      {typeof state === "object" && (
        <p className="problem" role="alert">
          {state.type === "refused" ? state.message
            : "No answer from the worker. The agent may have been adopted anyway. If it is still listed, you can try again."}
        </p>
      )}
      <div className="buttons">
        <button className="primary" disabled={!isLive}>Adopt</button>
        <button type="button" data-cancel onClick={onCancel}>Cancel</button>
        {!isLive && <span className="hint">Waits for the connection.</span>}
      </div>
    </form>
  );
}
