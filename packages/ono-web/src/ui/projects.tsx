import type { ProjectView, SessionView } from "ono-worker/view";
import { Decision } from "#ui/decision";
import type { Choice } from "#ui/decision";
import { useLive } from "#ui/live";
import { Empty, Row, SessionLink, Status } from "#ui/parts";
import type { Api } from "#web/api";
import { candidates, coordination, needsCoordinator, shownProjects } from "#web/attention";
import { HARNESS, VACANCY } from "#web/labels";

export function Projects() {
  const { view } = useLive();
  const projects = shownProjects(view);
  if (projects.length === 0) return <Empty>No projects yet. A coordinator creates one with projects_create.</Empty>;
  // Those without a coordinator are listed once, where they need a decision.
  const vacant = projects.filter(project => needsCoordinator(project, view));
  const led = projects.filter(project => !needsCoordinator(project, view));
  return (
    <>
      {vacant.length > 0 && (
        <section aria-label="Without a coordinator">
          <h2>{vacant.length === 1 ? "A project has no coordinator" : `${vacant.length} projects have no coordinator`}</h2>
          <ul className="rows">{vacant.map(project => <Vacancy key={project.id} project={project} />)}</ul>
        </section>
      )}
      {led.length > 0 && (
        <section aria-label="With a coordinator">
          <ul className="rows">{led.map(project => <Led key={project.id} project={project} />)}</ul>
        </section>
      )}
    </>
  );
}

function Facts({ project: { id, harness, placement, waiting } }: { project: ProjectView }) {
  const { view } = useLive();
  const members = view.sessions.filter(session => session.projectId === id);
  const working = members.filter(({ status }) => status === "working").length;
  return (
    <p className="facts">
      <span>{members.length === 1 ? "1 session" : `${members.length} sessions`}{working > 0 && `, ${working} working`}</span>
      {waiting > 0 && <span>{waiting === 1 ? "1 message waits" : `${waiting} messages wait`} for the coordinator</span>}
      {harness && <span>{HARNESS[harness]}</span>}
      <Placement placement={placement} />
    </p>
  );
}

export function Placement({ placement }: { placement: ProjectView["placement"] }) {
  if (!placement) return null;
  return <span>{placement.group === undefined ? "New tabs split another session" : `New tabs open in ${placement.group}`}</span>;
}

function Led({ project }: { project: ProjectView }) {
  const { view } = useLive();
  const role = coordination(project, view);
  return (
    <Row label={project.name}>
      <div className="line"><strong>{project.name}</strong>
        {role.type === "live" && <span className="led"><SessionLink agentId={role.session.agentId} /> <Status session={role.session} /></span>}
      </div>
      <Facts project={project} />
    </Row>
  );
}

/** The key of a Decision about the role: another project or another holder is another question. */
export const promotionKey = ({ id, coordinator }: ProjectView) => JSON.stringify([id, coordinator]);

/** Fills the role, or hands it over if someone has it. */
export function promotion(api: Api, project: ProjectView, session: SessionView, revision: number): Choice {
  const isVacant = project.coordinator === null;
  return {
    id: session.id,
    label: `Promote ${session.name}`,
    explain: `${session.name} becomes the coordinator of ${project.name} and gets ${
      project.waiting === 0 ? "its future messages" : `the ${project.waiting === 1 ? "message" : `${project.waiting} messages`} waiting for it`
    }.${isVacant ? "" : " The current coordinator becomes a worker."}`,
    run: () => api.coordinate({
      projectId: project.id, session: session.agentId, mode: isVacant ? "coordinate" : "promote", revision,
    }),
  };
}

function Vacancy({ project }: { project: ProjectView }) {
  const { view, api } = useLive();
  const members = candidates(project, view);
  const choices = members.map(session => ({
    ...promotion(api, project, session, view.revision), ...(members.length === 1 ? { shortcut: "p" } : {}),
  }));
  const reason = project.coordinator !== null ? "Its coordinator is no longer running."
    : project.vacancyReason === null ? "It never had one." : VACANCY[project.vacancyReason];
  return (
    <Row tone="alert" label={`${project.name}, no coordinator`}>
      <div className="line"><strong>{project.name}</strong><span>{reason}</span></div>
      <Facts project={project} />
      {choices.length > 0 ? <Decision key={promotionKey(project)} choices={choices} />
        : <p className="hint">No session of this project is open. Open one, and you can promote it here.</p>}
    </Row>
  );
}
