// A decision that only a person may make: choose, read what it does, confirm.
import { useState } from "react";
import { useLive } from "#ui/live";
import type { Outcome } from "#web/api";

export type Choice = {
  id: string;
  label: string;
  /** The letter that presses it while its row has the focus. */
  shortcut?: string;
  /** What will happen, shown before confirming. */
  explain: string;
  /** What the person has to say is true. Nobody can check it for them. */
  checks?: readonly string[];
  run: () => Promise<Outcome>;
};

type State =
  | { type: "idle" }
  | { type: "asking"; id: string; checked: ReadonlySet<string> }
  | { type: "sending" }
  | { type: "sent" }
  | { type: "failed"; outcome: Exclude<Outcome, { type: "done" }> };

/**
 * Give it a key that names exactly what is decided, so that a question never carries over to something
 * that took its place. It goes away with its row once the worker's next view has the result.
 */
export function Decision({ choices, blocked = null }: { choices: readonly Choice[]; blocked?: string | null }) {
  const { isLive } = useLive();
  const [state, setState] = useState<State>({ type: "idle" });
  const why = isLive ? blocked : "Waits for the connection.";

  const confirm = async (choice: Choice) => {
    setState({ type: "sending" });
    const outcome = await choice.run();
    setState(outcome.type === "done" ? { type: "sent" } : { type: "failed", outcome });
  };

  if (state.type === "sending") return <p className="decision" role="status">Sending…</p>;
  if (state.type === "sent") return <p className="decision" role="status">Sent.</p>;

  const chosen = state.type === "asking" ? choices.find(({ id }) => id === state.id) : undefined;
  if (state.type === "asking" && chosen) {
    const { checks = [] } = chosen;
    const toggle = (check: string) => {
      const checked = new Set(state.checked);
      if (!checked.delete(check)) checked.add(check);
      setState({ ...state, checked });
    };
    const isReady = why === null && checks.every(check => state.checked.has(check));
    return (
      <div className="decision asking" role="group" aria-label={chosen.label}>
        <p>{chosen.explain}</p>
        {checks.map((check, index) => (
          <label key={check} className="check">
            <input type="checkbox" autoFocus={index === 0} checked={state.checked.has(check)} onChange={() => toggle(check)} />
            {check}
          </label>
        ))}
        <div className="buttons">
          <button className="primary" autoFocus={checks.length === 0} disabled={!isReady} onClick={() => void confirm(chosen)}>
            {chosen.label}
          </button>
          <button data-cancel onClick={() => setState({ type: "idle" })}>Cancel</button>
          {why !== null && <span className="hint">{why}</span>}
        </div>
      </div>
    );
  }

  return (
    <div className="decision">
      {state.type === "failed" && (
        <p className="problem" role="alert">
          {state.outcome.type === "refused" ? state.outcome.message
            : "No answer from the worker. It may have been stored anyway. If this is still listed, you can try again."}
        </p>
      )}
      <div className="buttons">
        {choices.map(({ id, label, shortcut }) => (
          <button key={id} disabled={why !== null} data-key={shortcut} aria-keyshortcuts={shortcut}
            onClick={() => setState({ type: "asking", id, checked: new Set() })}>
            {label}{shortcut && <kbd aria-hidden="true">{shortcut}</kbd>}
          </button>
        ))}
        {why !== null && <span className="hint">{why}</span>}
      </div>
    </div>
  );
}
