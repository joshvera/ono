import { useNow } from "#ui/live";
import type { Problem, Snapshot } from "#web/connection";

function explain(problem: Problem): string {
  switch (problem.type) {
    case "unreachable":
      return `Cannot reach the worker. Check the address and your network, and that its WEB_ORIGIN is ${location.origin}.`;
    case "http": return `The worker answered with an error (${problem.status}).`;
    case "not_a_stream": return "Something answers at this address, but it is not an ono worker.";
    case "incompatible": return `The worker and this viewer are different versions: ${problem.reason}.`;
    case "ended": return "The connection was closed.";
    case "silent": return "The worker went silent.";
  }
}

type Props = { snapshot: Snapshot; endpoint: string; onRetry: () => void; onLeave: () => void };

export function LinkStatus({ snapshot: { link, view, heardAt }, endpoint, onRetry, onLeave }: Props) {
  const { wall } = useNow();
  const problem = link.type === "waiting" || link.type === "connecting" ? link.problem : null;
  const label = link.type === "live" ? "Live" : problem ? "Not connected" : "Connecting…";
  return (
    <div className="link" data-link={link.type === "live" ? "live" : problem ? "down" : "connecting"}>
      <span className="state" role="status"><i aria-hidden="true" />{label}</span>
      <span className="endpoint" title={endpoint}>{new URL(endpoint).host}</span>
      {problem && (
        <span className="trouble">
          {explain(problem)}
          {view && heardAt !== null && ` You see how things were at ${new Date(heardAt.wall).toLocaleTimeString()}.`}
          {link.type === "waiting" && ` Trying again in ${Math.max(0, Math.ceil((link.retryAt - wall) / 1_000))}s.`}
        </span>
      )}
      {link.type === "waiting" && <button onClick={onRetry}>Try now</button>}
      <button className="plain" onClick={onLeave}>Disconnect</button>
    </div>
  );
}
