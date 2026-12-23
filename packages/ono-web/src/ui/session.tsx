import type { ReactNode } from "react";
import { Decision } from "#ui/decision";
import { Unresolved } from "#ui/deliveries";
import { Approval } from "#ui/inbox";
import { useLive } from "#ui/live";
import { Ago, folder, Row, SessionLink, Status } from "#ui/parts";
import { promotion, promotionKey } from "#ui/projects";
import { Question } from "#ui/question";
import { Link } from "#ui/router";
import { Stop, Uncleared, Wait } from "#ui/tabs";
import { isOverdue, placementLabel, tabPlacement } from "#web/attention";
import { END, HARNESS, ROLE } from "#web/labels";
import { pathOf } from "#web/route";

export function Session({ agentId }: { agentId: string }) {
  const { view, seen, now, api } = useLive();
  const session = view.sessions.find(other => other.agentId === agentId);
  const back = <Link className="back" to={pathOf("sessions")}>All sessions</Link>;
  if (!session) {
    return <article className="detail">{back}<p className="empty">This session is archived or does not exist: <code>{agentId}</code></p></article>;
  }
  const { id, name, emoji, role, harness, host, projectId, createdAt, resumedFrom, turn, subagents, ended, waiting } = session;
  const project = view.projects.find(other => other.id === projectId);
  const placement = placementLabel(tabPlacement(session, project));
  const own = <T extends { session: string | null }>(entries: readonly T[]) => entries.filter(entry => entry.session === id);
  const open = [
    ...own(view.questions).map(question => <Question key={question.request} question={question} />),
    ...own(view.approvals).map(approval => <Approval key={approval.eventId} approval={approval} />),
    ...view.unresolved.filter(({ key }) => key.session === id).map(entry => <Unresolved key={entry.key.attempt} entry={entry} />),
    ...own(view.uncleared).map(tab => <Uncleared key={tab.session} tab={tab} />),
    ...own(view.waits).filter(wait => isOverdue(wait, seen, now)).map(wait => <Wait key={wait.reason} wait={wait} />),
    ...own(view.stops).map(stop => <Stop key={stop.turn} stop={stop} />),
  ];
  const canPromote = project && !project.archived && !ended && project.orchestrator !== id;
  return (
    <article className="detail" aria-label={name}>
      {back}
      <header><h2>{emoji} {name}</h2><Status session={session} /></header>
      {open.length > 0 && <ul className="rows">{open}</ul>}
      <dl className="about">
        <Fact name="Project">{project?.name ?? "None"}</Fact>
        {placement && <Fact name="Placement">{placement}</Fact>}
        <Fact name="Role">{ROLE[role]}</Fact>
        <Fact name="Agent">{HARNESS[harness]}</Fact>
        <Fact name="Machine">{host}</Fact>
        <Fact name="Folder"><code>{folder(session)}</code></Fact>
        <Fact name="Opened"><Ago at={createdAt} /></Fact>
        {ended && <Fact name="Ended">{END[ended.reason]}{ended.stranded && " during a turn"}</Fact>}
        {turn !== null && <Fact name="Turn"><code>{turn}</code></Fact>}
        {subagents > 0 && <Fact name="Subagents">{subagents} still running</Fact>}
        {waiting > 0 && <Fact name="Mailbox">{waiting === 1 ? "1 message waits" : `${waiting} messages wait`}</Fact>}
        {resumedFrom !== null && (
          <Fact name="Resumed from"><SessionLink agentId={view.sessions.find(other => other.id === resumedFrom)?.agentId ?? resumedFrom} /></Fact>
        )}
        <Fact name="Address"><code>{agentId}</code></Fact>
      </dl>
      {canPromote && (
        <ul className="rows"><Row label="Orchestrator role">
          <Decision key={promotionKey(project)} choices={[{ ...promotion(api, project, session, view.revision), shortcut: "p" }]} />
        </Row></ul>
      )}
      <section aria-label="Transcript">
        <h3>Transcript</h3>
        <p className="empty">
          Transcripts do not reach this viewer yet. To read the conversation, open the tab of {name} on {host}.
          Everything else on this page is live.
        </p>
      </section>
    </article>
  );
}

const Fact = ({ name, children }: { name: string; children: ReactNode }) => <div><dt>{name}</dt><dd>{children}</dd></div>;
