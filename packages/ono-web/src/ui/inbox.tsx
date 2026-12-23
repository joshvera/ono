import type { ApprovalView } from "ono-worker/view";
import { useLive } from "#ui/live";
import { Empty, Row, SessionLink } from "#ui/parts";
import { Question } from "#ui/question";

export function Inbox() {
  const { view: { approvals, questions } } = useLive();
  if (approvals.length + questions.length === 0) return <Empty>No agent is waiting for an answer.</Empty>;
  return (
    <>
      {questions.length > 0 && (
        <section aria-label="Questions">
          <h2>Questions</h2>
          <ul className="rows">{questions.map(question => <Question key={question.request} question={question} />)}</ul>
        </section>
      )}
      {approvals.length > 0 && (
        <section aria-label="Approvals">
          <h2>Approvals</h2>
          <p className="intro">Answer these in the agent’s own tab. Approving from here is not possible yet.</p>
          <ul className="rows">{approvals.map(approval => <Approval key={approval.eventId} approval={approval} />)}</ul>
        </section>
      )}
    </>
  );
}

export function Approval({ approval: { agentId, record, on } }: { approval: ApprovalView }) {
  return (
    <Row tone="alert">
      <div className="line"><SessionLink agentId={agentId} />{record !== null && <span>subagent <code>{record}</code></span>}</div>
      <p className="message">{on}</p>
      <p className="hint">Waits in its tab on {agentId.slice(0, agentId.indexOf(":"))}.</p>
    </Row>
  );
}
