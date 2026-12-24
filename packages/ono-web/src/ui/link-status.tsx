import { useNow } from "#ui/live";
import type { Problem, Snapshot } from "#web/connection";
import { isLocal, signInUrl } from "#web/settings";
import type { Access } from "#web/settings";

function explain(problem: Problem, isLocal: boolean): string {
  switch (problem.type) {
    case "unreachable":
      if (isLocal) return "Cannot reach the worker. It may be restarting, or the forward to it is closed.";
      return `Cannot reach the worker. Check the address and your network, and that its WEB_ORIGIN is ${location.origin}.`;
    case "http": return `The worker answered with an error (${problem.status}).`;
    case "not_a_stream": return "Something answers at this address, but it is not an ono worker.";
    case "incompatible": return `The worker and this viewer are different versions: ${problem.reason}.`;
    case "ended": return "The connection was closed.";
    case "silent": return "The worker went silent.";
  }
}

type Props = { snapshot: Snapshot; credentials: Access; onRetry: () => void; onLeave: () => void };

export function LinkStatus({ snapshot: { link, view, heardAt }, credentials, onRetry, onLeave }: Props) {
  const { endpoint } = credentials;
  const { wall } = useNow();
  const problem = link.type === "waiting" || link.type === "connecting" ? link.problem : null;
  // Access may want a sign-in for the worker's address alone. From here that looks like no network.
  const mayNeedSignIn = !isLocal(credentials) && credentials.token === null && problem?.type === "unreachable";
  const label = link.type === "live" ? "Live" : problem ? "Not connected" : "Connecting…";
  return (
    <div className="link" data-link={link.type === "live" ? "live" : problem ? "down" : "connecting"}>
      <span className="state" role="status"><i aria-hidden="true" />{label}</span>
      <span className="endpoint" title={endpoint}>{new URL(endpoint).host}</span>
      {problem && (
        <span className="trouble">
          {explain(problem, isLocal(credentials))}
          {view && heardAt !== null && ` You see how things were at ${new Date(heardAt.wall).toLocaleTimeString()}.`}
          {link.type === "waiting" && ` Trying again in ${Math.max(0, Math.ceil((link.retryAt - wall) / 1_000))}s.`}
          {mayNeedSignIn && <> Or <a href={signInUrl(endpoint)}>sign in again</a>.</>}
        </span>
      )}
      {link.type === "waiting" && <button onClick={onRetry}>Try now</button>}
      <button className="plain" onClick={onLeave}>{isLocal(credentials) ? "Sign out" : "Disconnect"}</button>
    </div>
  );
}
