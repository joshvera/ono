import type { StopView, UnclearedView, WaitView } from "ono-worker/view";
import { Decision } from "#ui/decision";
import { useLive } from "#ui/live";
import { Ago, Empty, Row, SessionLink } from "#ui/parts";
import { hasStopFailed, isOnline, isOverdue, isStuck, settlingMs } from "#web/attention";
import { STOP, TAB, WAIT } from "#web/labels";

export function Tabs() {
  const { view: { uncleared, waits, stops }, seen, now } = useLive();
  const overdue = waits.filter(wait => isOverdue(wait, seen, now));
  return (
    <>
      <section aria-label="Uncleared tabs">
        {uncleared.length === 0 ? overdue.length === 0 && <Empty>Every tab can take a prompt.</Empty> : (
          <>
            <p className="intro">These tabs take no prompt until someone has looked at them.</p>
            <ul className="rows">{uncleared.map(tab => <Uncleared key={tab.session} tab={tab} />)}</ul>
          </>
        )}
      </section>
      {overdue.length > 0 && (
        <section aria-label="Tabs that keep mail waiting">
          <h2>Mail waits for these tabs</h2>
          <ul className="rows">{overdue.map(wait => <Wait key={wait.session} wait={wait} />)}</ul>
        </section>
      )}
      {stops.length > 0 && (
        <section aria-label="Stops">
          <h2>Stops that have not ended their turn</h2>
          <ul className="rows">{stops.map(stop => <Stop key={`${stop.session} ${stop.turn}`} stop={stop} />)}</ul>
        </section>
      )}
    </>
  );
}

const EMPTY = "Nothing of ours is in the composer.";
const RESTS = "No turn is about to start.";

export function Uncleared({ tab }: { tab: UnclearedView }) {
  const { view, seen, now, api } = useLive();
  const { agentId, states, clear, clearing, failed } = tab;
  const deletes = "state" in clear && clear.state === "dirty";
  const settling = settlingMs(tab, seen, now);
  const host = agentId.slice(0, agentId.indexOf(":"));
  const attempt = "attempt" in clear ? clear.attempt : null;
  const hold = "hold" in clear ? clear.hold : null;
  const names = [hold === null ? null : `hold ${hold}`, attempt === null ? null : `attempt ${attempt}`].filter(name => name !== null);
  return (
    <Row {...(settling === 0 && !clearing ? { tone: "alert" as const } : {})}>
      <div className="line"><SessionLink agentId={agentId} />
        {states.map(state => <span key={state} className="tag">{TAB[state].label}</span>)}
        {isStuck(tab, seen, now) && <strong className="stuck">Stuck</strong>}
      </div>
      {states.map(state => <p key={state}>{state === "submitted" && settling === 0
        ? "The agent took a prompt over a minute ago but shows no turn." : TAB[state].explain}</p>)}
      {failed && <p className="problem">The last clear could not empty the composer. Empty it by hand, or try again.</p>}
      <p className="facts">
        {hold !== null && <span>Hold <code>{hold}</code></span>}
        {attempt !== null && <span>Attempt <code>{attempt}</code></span>}
      </p>
      {clearing ? (
        <p className="decision" role="status">
          {isOnline(view, host) ? "Clearing…" : `Will be cleared once ${host} is online again.`}
        </p>
      ) : (
        <Decision key={JSON.stringify(clear)}
          blocked={settling > 0 ? `Normal for a moment. Stuck in ${Math.ceil(settling / 1_000)}s.` : null}
          choices={[{
            id: "clear", label: "Clear", shortcut: "c", checks: deletes ? [RESTS] : [EMPTY, RESTS], run: () => api.clear(clear),
            explain: deletes
              ? `Deletes everything in the composer, also a draft that someone has typed there, and lifts ${names.join(" and ")}. Look at the tab on ${host} first.`
              : `Lifts ${names.join(" and ")}, so the next prompt is typed into this tab. Nobody can check this for you: look at the tab on ${host} first.`,
          }]} />
      )}
    </Row>
  );
}

export function Wait({ wait: { agentId, reason, since } }: { wait: WaitView }) {
  return (
    <Row tone="alert">
      <div className="line"><SessionLink agentId={agentId} /><strong className="stuck">{WAIT[reason].label}</strong><span>since <Ago at={since} /></span></div>
      <p>{WAIT[reason].explain}</p>
    </Row>
  );
}

export function Stop({ stop }: { stop: StopView }) {
  const { seen, now } = useLive();
  const { agentId, turn, requestedAt, result } = stop;
  const hasFailed = hasStopFailed(stop, seen, now);
  return (
    <Row {...(hasFailed ? { tone: "alert" as const } : {})}>
      <div className="line"><SessionLink agentId={agentId} /><span>stop asked for <Ago at={requestedAt} /></span>
        {hasFailed && <strong className="stuck">Did not work</strong>}
      </div>
      <p>{!hasFailed ? "Waiting for the turn to end." : result === null ? "The machine has not answered, and the turn is still open." : STOP[result]}</p>
      <p className="facts"><span>Turn <code>{turn}</code></span></p>
    </Row>
  );
}
