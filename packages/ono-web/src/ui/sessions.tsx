import { useState } from "react";
import type { SessionView } from "ono-worker/view";
import { ByHand } from "#ui/by-hand";
import { useLive } from "#ui/live";
import { duration, Empty, folder, Status } from "#ui/parts";
import { Link } from "#ui/router";
import { Session } from "#ui/session";
import { groupSessions, isOverdue, isStuck, placementLabel } from "#web/attention";
import { END, HARNESS, TAB, WAIT } from "#web/labels";
import { pathOf } from "#web/route";

export function Sessions({ agentId }: { agentId: string | null }) {
  const { view } = useLive();
  const [filter, setFilter] = useState("");
  const groups = groupSessions(view, filter);
  return (
    <div className="split" data-open={agentId !== null}>
      <div className="list">
        <input data-filter type="search" value={filter} onChange={event => setFilter(event.currentTarget.value)}
          placeholder="Filter by name, status, machine or folder" aria-label="Filter sessions" />
        {groups.length === 0 && <Empty>{view.sessions.length === 0 ? "No sessions yet." : "No session matches."}</Empty>}
        <ByHand />
        {groups.map(({ id, project, placement, sessions }) => (
          <section key={id} aria-label={[project?.name ?? "No project", placementLabel(placement)].filter(Boolean).join(", ")}>
            <h2>{project?.name ?? "No project"}{project?.archived && " (archived)"}
              {placement && <small>{placementLabel(placement)}</small>}</h2>
            <ul className="rows">
              {sessions.map(session => <li key={session.id}><SessionRow session={session} isOpen={session.agentId === agentId} /></li>)}
            </ul>
          </section>
        ))}
      </div>
      {agentId === null ? <div className="detail"><Empty>Choose a session to see what it is doing.</Empty></div>
        : <Session key={agentId} agentId={agentId} />}
    </div>
  );
}

function SessionRow({ session, isOpen }: { session: SessionView; isOpen: boolean }) {
  const { view, seen, now } = useLive();
  const { id, agentId, name, emoji, role, harness, host, createdAt, ended, waiting, subagents } = session;
  const tab = view.uncleared.find(other => other.session === id);
  const wait = view.waits.find(other => other.session === id);
  const lost = view.unresolved.filter(({ key }) => key.session === id).length;
  return (
    <Link to={pathOf("sessions", agentId)} className="row session" data-row="" aria-current={isOpen ? "page" : undefined}
      data-tone={ended ? "quiet" : undefined}>
      <span className="name">{emoji} {name}</span>
      <Status session={session} />
      <span className="where">{HARNESS[harness]} on {host}, {folder(session)}</span>
      <span className="age">{duration(now.wall - createdAt)}</span>
      <span className="tags">
        {role === "orchestrator" && <span className="tag role">Orchestrator</span>}
        {ended && <span className="tag">{END[ended.reason]}{ended.stranded && " during a turn"}</span>}
        {tab?.states.map(state => <span key={state} className="tag warn">{state === "submitted" && isStuck(tab, seen, now) ? "Stuck" : TAB[state].label}</span>)}
        {wait && isOverdue(wait, seen, now) && <span className="tag warn">{WAIT[wait.reason].label}</span>}
        {lost > 0 && <span className="tag warn">{lost} unresolved</span>}
        {waiting > 0 && <span className="tag">{waiting} waiting</span>}
        {subagents > 0 && <span className="tag">{subagents === 1 ? "1 subagent" : `${subagents} subagents`}</span>}
      </span>
    </Link>
  );
}
