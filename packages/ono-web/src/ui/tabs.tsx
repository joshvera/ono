import type { StopView, UnclearedView } from "ono-worker/view";
import { Decision } from "#ui/decision";
import { useLive } from "#ui/live";
import { Ago, Empty, Row, SessionLink } from "#ui/parts";
import { hasStopFailed, isOnline, isStuck, settlingMs } from "#web/attention";
import { STOP, TAB } from "#web/labels";

export function Tabs() {
  const { view: { uncleared, stops } } = useLive();
  return (
    <>
      <section aria-label="Uncleared tabs">
        {uncleared.length === 0 ? <Empty>Every tab can take a prompt.</Empty> : (
          <>
            <p className="intro">These tabs take no prompt until someone has looked at them.</p>
            <ul className="rows">{uncleared.map(tab => <Uncleared key={tab.session} tab={tab} />)}</ul>
          </>
        )}
      </section>
      {stops.length > 0 && (
        <section aria-label="Stops">
          <h2>Stops that have not ended their turn</h2>
          <ul className="rows">{stops.map(stop => <Stop key={`${stop.session} ${stop.turn}`} stop={stop} />)}</ul>
        </section>
      )}
    </>
  );
}

const CHECKS = ["Nothing of ours is in the composer.", "No turn is about to start."];

export function Uncleared({ tab }: { tab: UnclearedView }) {
  const { view, seen, now, api } = useLive();
  const { agentId, states, clear, clearing } = tab;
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
            id: "clear", label: "Clear", shortcut: "c", checks: CHECKS, run: () => api.clear(clear),
            explain: `Lifts ${names.join(" and ")}, so the next prompt is typed into this tab. Nobody can check this for you: look at the tab on ${host} first.`,
          }]} />
      )}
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
