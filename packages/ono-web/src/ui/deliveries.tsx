import type { UnresolvedView } from "ono-worker/view";
import type { SettleAction } from "ono-otp/contract";
import { Decision } from "#ui/decision";
import { useLive } from "#ui/live";
import { Ago, Empty, MessageText, Row, SessionLink } from "#ui/parts";
import { SETTLE, SIGNAL } from "#web/labels";

const ACTIONS: readonly { action: SettleAction; shortcut: string }[] = [
  { action: "read", shortcut: "r" }, { action: "resend", shortcut: "s" }, { action: "release", shortcut: "l" },
];

export function Deliveries() {
  const { view: { unresolved, retained } } = useLive();
  return (
    <>
      <section aria-label="Unresolved">
        {unresolved.length === 0 ? <Empty>Every message arrived, or still waits for its turn.</Empty> : (
          <>
            <p className="intro">
              These were typed into a tab, but nothing shows whether the agent got them. Look at the tab, then say what happened.
              This is about the message only. The tab itself is cleared under Tabs.
            </p>
            <dl className="legend">
              {ACTIONS.map(({ action }) => <div key={action}><dt>{SETTLE[action].label}</dt><dd>{SETTLE[action].when}</dd></div>)}
            </dl>
            <ul className="rows">{unresolved.map(entry => <Unresolved key={entry.key.attempt} entry={entry} />)}</ul>
          </>
        )}
      </section>
      {retained.length > 0 && (
        <section aria-label="Without a receiver">
          <h2>Nobody left to receive these</h2>
          <ul className="rows">
            {retained.map(({ message, text, createdAt, expiresAt, from }) => (
              <Row key={message} tone="quiet">
                <div className="line"><From from={from} /><Ago at={createdAt} /></div>
                <MessageText text={text} />
                <p className="hint">Kept to read until {new Date(expiresAt).toLocaleString()}.</p>
              </Row>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

export function Unresolved({ entry: { key, agentId, text, from, startedAt } }: { entry: UnresolvedView }) {
  const { api } = useLive();
  return (
    <Row tone="alert">
      <div className="line"><span>To <SessionLink agentId={agentId} /></span><From from={from} /><span>typed <Ago at={startedAt} /></span></div>
      <MessageText text={text} />
      <Decision key={key.attempt} choices={ACTIONS.map(({ action, shortcut }) => ({
        id: action, shortcut, label: SETTLE[action].label, explain: SETTLE[action].does, run: () => api.settle(key, action),
      }))} />
    </Row>
  );
}

function From({ from }: { from: UnresolvedView["from"] }) {
  const { view } = useLive();
  if (from.type === "prompt") return <span>a prompt</span>;
  const worker = view.sessions.find(({ id }) => id === from.worker);
  return <span>a signal: {worker ? <SessionLink agentId={worker.agentId} /> : <code>{from.worker}</code>} {SIGNAL[from.kind]}</span>;
}
