import { Fragment } from "react";
import type { UnresolvedView } from "ono-worker/view";
import type { SettleAction } from "ono-otp/contract";
import { Decision } from "#ui/decision";
import { useLive } from "#ui/live";
import { Ago, Empty, MessageText, Row, SessionLink, Status } from "#ui/parts";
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
              These were sent to a tab, but nothing shows whether the agent got them. Look at the tab, then say what happened.
              This is about the message. If the tab still needs you afterwards, it is under Tabs.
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

export function Unresolved({ entry }: { entry: UnresolvedView }) {
  const { key, agentId, text, from, startedAt, seen, hasTurnSince } = entry;
  const { view, api } = useLive();
  const session = view.sessions.find(({ id }) => id === key.session);
  return (
    <Row tone="alert">
      <div className="line"><span>To <SessionLink agentId={agentId} /></span><From from={from} /><span>sent <Ago at={startedAt} /></span>
        {session && <Status session={session} />}
      </div>
      {hasTurnSince && <p><strong>A turn has run in this tab since.</strong> It may have been this message, so look before you resend it.</p>}
      <MessageText text={text} />
      <Decision key={key.attempt} choices={ACTIONS.map(({ action, shortcut }) => ({
        id: action, shortcut, label: SETTLE[action].label, explain: SETTLE[action].does, run: () => api.settle(key, action, seen),
      }))} />
    </Row>
  );
}

function From({ from }: { from: UnresolvedView["from"] }) {
  const { view } = useLive();
  const nameOf = (session: string) => {
    const worker = view.sessions.find(({ id }) => id === session);
    return worker ? <SessionLink agentId={worker.agentId} /> : <code>{session}</code>;
  };
  switch (from.type) {
    case "prompt": return <span>a prompt</span>;
    case "timer": return <span>the timer {from.name}</span>;
    case "signal": return <span>a signal: {nameOf(from.worker)} {SIGNAL[from.kind]}</span>;
    case "wake": return <span>signals of {from.workers.map((worker, at) => <Fragment key={worker}>{at > 0 && ", "}{nameOf(worker)}</Fragment>)}</span>;
  }
}
