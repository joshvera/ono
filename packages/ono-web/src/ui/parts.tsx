// Small pieces that several sections share.
import type { ReactNode } from "react";
import { useLive } from "#ui/live";
import { Link } from "#ui/router";
import { isOnline } from "#web/attention";
import { STATUS } from "#web/labels";
import { pathOf } from "#web/route";
import type { SessionView } from "ono-worker/view";

/** "5s", "12m", "3h" or "4d". The two clocks may differ a little, so never negative. */
export function duration(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1_000));
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3_600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86_400) return `${Math.floor(seconds / 3_600)}h`;
  return `${Math.floor(seconds / 86_400)}d`;
}

/** The path alone. Its machine is always named next to it. */
export const folder = ({ workspace, host }: Pick<SessionView, "workspace" | "host">) =>
  workspace.startsWith(`file://${host}/`) ? workspace.slice(`file://${host}`.length) : workspace;

export function Ago({ at }: { at: number }) {
  const { now } = useLive();
  return <time dateTime={new Date(at).toISOString()} title={new Date(at).toLocaleString()}>{duration(now.wall - at)} ago</time>;
}

/** The machine matters: what a session did last says little if its machine is gone. */
export function Status({ session: { status, host } }: { session: SessionView }) {
  const { view } = useLive();
  return (
    <span className="status" data-status={status}>
      <i aria-hidden="true" />{STATUS[status]}
      {!isOnline(view, host) && <span className="offline"> (machine offline)</span>}
    </span>
  );
}

/** By name if the view has it. A session that is being deleted is only an address. */
export function SessionLink({ agentId }: { agentId: string }) {
  const { view } = useLive();
  const session = view.sessions.find(other => other.agentId === agentId);
  if (!session) return <code>{agentId}</code>;
  return <Link className="session-link" to={pathOf("sessions", agentId)}>{session.emoji} {session.name}</Link>;
}

export function Row({ children, tone, label }: { children: ReactNode; tone?: "alert" | "quiet"; label?: string }) {
  return <li className="row" data-row data-tone={tone} tabIndex={-1} aria-label={label}>{children}</li>;
}

export const Empty = ({ children }: { children: ReactNode }) => <p className="empty">{children}</p>;

/** The whole text, folded after its first line if there is more. */
export function MessageText({ text }: { text: string }) {
  const [first = "", ...rest] = text.split("\n");
  if (rest.length === 0 && first.length <= 160) return <p className="message">{first}</p>;
  return (
    <details className="message">
      <summary>{first.length > 160 ? `${first.slice(0, 160)}…` : first}</summary>
      <pre>{text}</pre>
    </details>
  );
}
